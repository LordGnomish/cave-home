// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! The real-time WebSocket subscription engine, shared by all three pillars.
//!
//! UniFi streams live state over WebSockets — the Network event feed
//! (`/wss/s/{site}/events`), the Protect binary update feed
//! (`/proxy/protect/ws/updates`) and the Access notifications feed
//! (`/api/v1/developer/devices/notifications`). They differ only in **URL** and
//! **auth header** (cookie + CSRF for Network/Protect, bearer for Access), so a
//! single engine drives all three:
//!
//! - [`WsRequest`] — the URL + headers, with one builder per pillar (pure,
//!   tested).
//! - [`WsConnection`] / [`WsConnector`] — the async seam (mirroring
//!   [`crate::transport::HttpTransport`]). [`MockWsConnector`] replays canned
//!   frames offline; [`TungsteniteConnector`] is the real `tokio-tungstenite` +
//!   `rustls` client that tolerates the console's self-signed certificate.
//! - [`EventPump`] — drains a connection, counts every frame into [`Metrics`]
//!   per pillar, and forwards frames to an [`mpsc`] channel; the typed
//!   [`EventPump::access_notifications`] decodes each frame to an
//!   [`AccessNotification`] so the intercom path gets structured events.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::sync::mpsc;

use crate::access::AccessConfig;
use crate::access::types::AccessNotification;
use crate::auth::Session;
use crate::console::Console;
use crate::error::{Result, UnifiError};
use crate::metrics::Metrics;

/// A WebSocket frame in either direction.
#[derive(Clone, PartialEq, Eq)]
pub enum WsMessage {
    /// A UTF-8 text frame (Network / Access JSON).
    Text(String),
    /// A binary frame (Protect's packed update protocol).
    Binary(Vec<u8>),
    /// A ping (the engine answers with a pong).
    Ping(Vec<u8>),
    /// A pong.
    Pong(Vec<u8>),
    /// The peer closed the stream.
    Close,
}

/// How long it is, and not what is in it.
impl fmt::Debug for WsMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, length) = match self {
            Self::Text(text) => ("Text", text.len()),
            Self::Binary(bytes) => ("Binary", bytes.len()),
            Self::Ping(bytes) => ("Ping", bytes.len()),
            Self::Pong(bytes) => ("Pong", bytes.len()),
            Self::Close => return f.write_str("Close"),
        };
        write!(f, "{kind}({length} bytes)")
    }
}

impl WsMessage {
    /// Whether this frame carries application data (text or binary).
    #[must_use]
    pub fn is_data(&self) -> bool {
        matches!(self, Self::Text(_) | Self::Binary(_))
    }
}

/// The pillar a subscription belongs to (the metrics label).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pillar {
    /// Network controller event feed.
    Network,
    /// Protect binary update feed.
    Protect,
    /// Access notifications feed.
    Access,
}

impl Pillar {
    /// The metrics label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Protect => "protect",
            Self::Access => "access",
        }
    }
}

/// A WebSocket connection request: where to connect and with what headers.
#[derive(Clone, PartialEq, Eq)]
pub struct WsRequest {
    /// The absolute `ws://`/`wss://` URL.
    pub url: String,
    /// The handshake headers (auth, etc.).
    pub headers: Vec<(String, String)>,
}

/// With the names of the headers and without what is in them.
impl fmt::Debug for WsRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("WsRequest")
            .field("url", &self.url)
            .field("headers", &names)
            .finish()
    }
}

impl WsRequest {
    /// The Network controller event-stream subscription, authorized by the
    /// console [`Session`] (cookie + CSRF).
    #[must_use]
    pub fn network_events(console: &Console, site: &str, session: &Session) -> Self {
        Self {
            url: console.network_events_ws_url(site),
            headers: session.headers(),
        }
    }

    /// The Protect binary update-stream subscription, authorized by the console
    /// [`Session`].
    #[must_use]
    pub fn protect_updates(console: &Console, session: &Session) -> Self {
        Self {
            url: console.protect_updates_ws_url(),
            headers: session.headers(),
        }
    }

    /// The Access notifications subscription, authorized by the Access bearer
    /// token.
    #[must_use]
    pub fn access_notifications(config: &AccessConfig) -> Self {
        Self {
            url: config.notifications_ws_url(),
            headers: vec![(
                "Authorization".to_string(),
                format!("Bearer {}", config.token()),
            )],
        }
    }
}

/// An open WebSocket connection: receive frames, send frames.
#[async_trait]
pub trait WsConnection: Send {
    /// Receive the next frame, or `None` when the stream is closed.
    ///
    /// # Errors
    /// [`UnifiError::WebSocket`] on a protocol fault.
    async fn recv(&mut self) -> Result<Option<WsMessage>>;

    /// Send a frame (e.g. a pong, or a keep-alive).
    ///
    /// # Errors
    /// [`UnifiError::WebSocket`] if the frame cannot be sent.
    async fn send(&mut self, message: WsMessage) -> Result<()>;
}

/// Opens [`WsConnection`]s for [`WsRequest`]s.
#[async_trait]
pub trait WsConnector: Send + Sync {
    /// Connect, performing the handshake.
    ///
    /// # Errors
    /// [`UnifiError::WebSocket`] on a handshake / transport fault.
    async fn connect(&self, request: WsRequest) -> Result<Box<dyn WsConnection>>;
}

/// A deterministic, offline [`WsConnection`] that replays queued frames then
/// reports the stream closed, recording everything sent.
pub struct MockWsConnection {
    incoming: VecDeque<Result<Option<WsMessage>>>,
    sent: Arc<Mutex<Vec<WsMessage>>>,
}

impl MockWsConnection {
    /// A connection that will yield `frames` (each as one `recv`), then `None`.
    #[must_use]
    pub fn new(frames: Vec<WsMessage>) -> Self {
        let mut incoming: VecDeque<Result<Option<WsMessage>>> =
            frames.into_iter().map(|f| Ok(Some(f))).collect();
        incoming.push_back(Ok(None));
        Self {
            incoming,
            sent: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// A handle to the frames the driver has sent back.
    #[must_use]
    pub fn sent_handle(&self) -> Arc<Mutex<Vec<WsMessage>>> {
        Arc::clone(&self.sent)
    }
}

#[async_trait]
impl WsConnection for MockWsConnection {
    async fn recv(&mut self) -> Result<Option<WsMessage>> {
        self.incoming.pop_front().unwrap_or(Ok(None))
    }

    async fn send(&mut self, message: WsMessage) -> Result<()> {
        self.sent.lock().push(message);
        Ok(())
    }
}

/// A [`WsConnector`] that hands out pre-built [`MockWsConnection`]s.
pub struct MockWsConnector {
    queue: Mutex<VecDeque<Vec<WsMessage>>>,
    requests: Mutex<Vec<WsRequest>>,
}

impl MockWsConnector {
    /// A connector that yields one connection per queued frame-set.
    #[must_use]
    pub fn new(connections: Vec<Vec<WsMessage>>) -> Self {
        Self {
            queue: Mutex::new(connections.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// The requests this connector has been asked to open.
    #[must_use]
    pub fn requests(&self) -> Vec<WsRequest> {
        self.requests.lock().clone()
    }
}

#[async_trait]
impl WsConnector for MockWsConnector {
    async fn connect(&self, request: WsRequest) -> Result<Box<dyn WsConnection>> {
        self.requests.lock().push(request);
        let frames = self
            .queue
            .lock()
            .pop_front()
            .ok_or_else(|| UnifiError::WebSocket("no mock connection queued".into()))?;
        Ok(Box::new(MockWsConnection::new(frames)))
    }
}

/// Drains a [`WsConnection`], counting frames into [`Metrics`] and forwarding
/// the data frames to a channel.
pub struct EventPump {
    metrics: Arc<Metrics>,
}

impl EventPump {
    /// A pump reporting into `metrics`.
    #[must_use]
    pub fn new(metrics: Arc<Metrics>) -> Self {
        Self { metrics }
    }

    /// Run the receive loop until the stream closes: every data frame is
    /// counted (per `pillar`) and sent to `out`; pings are answered with pongs.
    /// Returns the number of data frames forwarded.
    ///
    /// # Errors
    /// A transport / protocol fault, or [`UnifiError::WebSocket`] if `out` is
    /// dropped by the receiver.
    pub async fn run(
        &self,
        mut conn: Box<dyn WsConnection>,
        pillar: Pillar,
        out: mpsc::Sender<WsMessage>,
    ) -> Result<u64> {
        let mut count = 0u64;
        loop {
            match conn.recv().await? {
                None | Some(WsMessage::Close) => break,
                Some(WsMessage::Ping(payload)) => {
                    conn.send(WsMessage::Pong(payload)).await?;
                }
                Some(WsMessage::Pong(_)) => {}
                Some(data) => {
                    self.metrics.record_ws_event(pillar.label());
                    count += 1;
                    out.send(data)
                        .await
                        .map_err(|_| UnifiError::WebSocket("event receiver dropped".into()))?;
                }
            }
        }
        Ok(count)
    }

    /// Drive an Access notifications connection, decoding each text frame into an
    /// [`AccessNotification`] forwarded to `out`. Non-text / unparseable frames
    /// are counted but skipped. Returns the number of notifications forwarded.
    ///
    /// # Errors
    /// A transport / protocol fault, or if `out` is dropped.
    pub async fn access_notifications(
        &self,
        mut conn: Box<dyn WsConnection>,
        out: mpsc::Sender<AccessNotification>,
    ) -> Result<u64> {
        let mut count = 0u64;
        loop {
            match conn.recv().await? {
                None | Some(WsMessage::Close) => break,
                Some(WsMessage::Ping(p)) => conn.send(WsMessage::Pong(p)).await?,
                Some(WsMessage::Text(text)) => {
                    self.metrics.record_ws_event(Pillar::Access.label());
                    if let Ok(note) = AccessNotification::parse(&text) {
                        count += 1;
                        out.send(note).await.map_err(|_| {
                            UnifiError::WebSocket("notification receiver dropped".into())
                        })?;
                    }
                }
                Some(_) => {}
            }
        }
        Ok(count)
    }
}

// ---------------------------------------------------------------------------
// The real tokio-tungstenite + rustls connector.
// ---------------------------------------------------------------------------

pub use real::TungsteniteConnector;

mod real {
    use super::{Result, UnifiError, WsConnection, WsConnector, WsMessage, WsRequest};
    use crate::tls::{self, ConsoleCertificate};
    use async_trait::async_trait;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::net::TcpStream;
    use tokio::time::{Instant, timeout, timeout_at};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
    use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
    use tokio_tungstenite::tungstenite::{Error, Message};
    use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

    /// The real WebSocket connector: `tokio-tungstenite` over `rustls`,
    /// configured to accept the console's self-signed certificate (the same
    /// trust posture as [`crate::transport::ReqwestTransport`]).
    #[derive(Clone)]
    pub struct TungsteniteConnector {
        tls: std::result::Result<Arc<rustls::ClientConfig>, rustls::Error>,
    }

    impl std::fmt::Debug for TungsteniteConnector {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("TungsteniteConnector")
                .finish_non_exhaustive()
        }
    }

    impl TungsteniteConnector {
        /// Build a connector that trusts the console's self-signed certificate.
        #[must_use]
        pub fn new() -> Self {
            // The settings are the same for every connection and work, or this
            // program could not use rustls at all.
            let tls = tls::client(Arc::new(no_verify::NoVerify::new()));
            Self {
                tls: tls.map(Arc::new),
            }
        }

        /// Build a connector that talks to the console with this certificate
        /// and to nobody else.
        #[must_use]
        pub fn trusting(certificate: &Arc<ConsoleCertificate>) -> Self {
            Self {
                tls: certificate.client().map(Arc::new),
            }
        }
    }

    impl Default for TungsteniteConnector {
        fn default() -> Self {
            Self::new()
        }
    }

    /// How long a console may take to open a stream of messages.
    const CONNECT_LIMIT: Duration = Duration::from_secs(10);

    /// How long a stream may be silent before the console is asked whether it
    /// is still there, and how long it may take to answer. aiounifi asks every
    /// 15 seconds and py-unifi-access every 30 (both MIT).
    const SILENCE: Duration = Duration::from_secs(20);
    const ANSWER: Duration = Duration::from_secs(10);

    /// How long a message may be. The longest that a console sends is one
    /// device with everything about it.
    const LONGEST: usize = 4 * 1024 * 1024;

    /// The live connection: a tungstenite stream mapped to [`WsMessage`].
    ///
    /// A console that has gone without a word is noticed: when nothing comes for
    /// a while it is asked, and when it does not answer the connection is over.
    pub struct TungsteniteConnection {
        stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
        /// When the silence has lasted too long.
        until: Instant,
        /// Whether the console has been asked since it said something.
        is_asked: bool,
    }

    /// The error for a connection that could not be made, with the status the
    /// console has answered if it has.
    fn refused(error: Error) -> UnifiError {
        match error {
            Error::Http(response) => {
                let status = response.status().as_u16();
                UnifiError::from_status(status, format!("HTTP {status}"))
            }
            other => UnifiError::WebSocket(other.to_string()),
        }
    }

    fn to_ws(message: Message) -> Option<WsMessage> {
        match message {
            Message::Text(t) => Some(WsMessage::Text(t.to_string())),
            Message::Binary(b) => Some(WsMessage::Binary(b.to_vec())),
            Message::Ping(p) => Some(WsMessage::Ping(p.to_vec())),
            Message::Pong(p) => Some(WsMessage::Pong(p.to_vec())),
            Message::Close(_) => Some(WsMessage::Close),
            Message::Frame(_) => None,
        }
    }

    #[async_trait]
    impl WsConnection for TungsteniteConnection {
        async fn recv(&mut self) -> Result<Option<WsMessage>> {
            loop {
                let Ok(next) = timeout_at(self.until, self.stream.next()).await else {
                    if self.is_asked {
                        let gone = "the console does not answer any more";
                        return Err(UnifiError::WebSocket(gone.to_owned()));
                    }
                    self.is_asked = true;
                    self.until = Instant::now() + ANSWER;
                    let question = self.stream.send(Message::Ping(Vec::new().into()));
                    if !matches!(timeout_at(self.until, question).await, Ok(Ok(()))) {
                        let gone = "nothing can be sent to the console any more";
                        return Err(UnifiError::WebSocket(gone.to_owned()));
                    }
                    continue;
                };
                match next {
                    None => return Ok(None),
                    Some(Ok(msg)) => {
                        self.is_asked = false;
                        self.until = Instant::now() + SILENCE;
                        if let Some(m) = to_ws(msg) {
                            return Ok(Some(m));
                        }
                        // a raw frame we don't surface; keep reading
                    }
                    Some(Err(e)) => {
                        return Err(UnifiError::WebSocket(e.to_string()));
                    }
                }
            }
        }

        async fn send(&mut self, message: WsMessage) -> Result<()> {
            let msg = match message {
                WsMessage::Text(t) => Message::Text(t.into()),
                WsMessage::Binary(b) => Message::Binary(b.into()),
                WsMessage::Ping(p) => Message::Ping(p.into()),
                WsMessage::Pong(p) => Message::Pong(p.into()),
                WsMessage::Close => Message::Close(None),
            };
            self.stream
                .send(msg)
                .await
                .map_err(|e| UnifiError::WebSocket(e.to_string()))
        }
    }

    #[async_trait]
    impl WsConnector for TungsteniteConnector {
        async fn connect(&self, request: WsRequest) -> Result<Box<dyn WsConnection>> {
            let mut req = request
                .url
                .as_str()
                .into_client_request()
                .map_err(|e| UnifiError::WebSocket(format!("bad ws url: {e}")))?;
            for (name, value) in &request.headers {
                let header = HeaderName::from_bytes(name.as_bytes())
                    .map_err(|e| UnifiError::WebSocket(format!("bad header name: {e}")))?;
                let val = HeaderValue::from_str(value)
                    .map_err(|e| UnifiError::WebSocket(format!("bad header value: {e}")))?;
                req.headers_mut().insert(header, val);
            }
            let tls = self.tls.clone();
            let tls = tls.map_err(|e| UnifiError::WebSocket(format!("tls: {e}")))?;
            let connector = Connector::Rustls(tls);
            let limits = WebSocketConfig::default()
                .max_message_size(Some(LONGEST))
                .max_frame_size(Some(LONGEST));
            // Without the delay that TCP puts between small packets.
            let connecting = tokio_tungstenite::connect_async_tls_with_config(
                req,
                Some(limits),
                true,
                Some(connector),
            );
            let (stream, _resp) = timeout(CONNECT_LIMIT, connecting)
                .await
                .map_err(|_| UnifiError::Transport("the console does not answer".into()))?
                .map_err(refused)?;
            Ok(Box::new(TungsteniteConnection {
                stream,
                until: Instant::now() + SILENCE,
                is_asked: false,
            }))
        }
    }

    /// A rustls certificate verifier that accepts any server certificate — the
    /// LAN-appliance trust posture (no public CA brokers a self-signed console
    /// cert; Charter §9 keeps us off the cloud that otherwise would). No
    /// `unsafe` is involved.
    mod no_verify {
        use rustls::client::danger::{
            HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
        };
        use rustls::crypto::{
            WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
        };
        use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
        use rustls::{DigitallySignedStruct, Error, SignatureScheme};

        #[derive(Debug)]
        pub struct NoVerify {
            algorithms: WebPkiSupportedAlgorithms,
        }

        impl NoVerify {
            pub fn new() -> Self {
                // The provider the connector's own config is built with.
                Self {
                    algorithms: crate::tls::provider().signature_verification_algorithms,
                }
            }
        }

        impl ServerCertVerifier for NoVerify {
            fn verify_server_cert(
                &self,
                _end_entity: &CertificateDer<'_>,
                _intermediates: &[CertificateDer<'_>],
                _server_name: &ServerName<'_>,
                _ocsp_response: &[u8],
                _now: UnixTime,
            ) -> Result<ServerCertVerified, Error> {
                Ok(ServerCertVerified::assertion())
            }

            fn verify_tls12_signature(
                &self,
                message: &[u8],
                cert: &CertificateDer<'_>,
                dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, Error> {
                verify_tls12_signature(message, cert, dss, &self.algorithms)
            }

            fn verify_tls13_signature(
                &self,
                message: &[u8],
                cert: &CertificateDer<'_>,
                dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, Error> {
                verify_tls13_signature(message, cert, dss, &self.algorithms)
            }

            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                self.algorithms.supported_schemes()
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::no_verify::NoVerify;
        use super::{TungsteniteConnector, WsConnector, WsRequest};
        use crate::error::UnifiError;
        use futures_util::StreamExt;
        use rustls::client::danger::ServerCertVerifier;
        use tokio::net::TcpListener;
        use tokio_tungstenite::accept_async;
        use tokio_tungstenite::tungstenite::Message;

        type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

        /// The other end is there and says nothing, not even that it is there.
        #[tokio::test]
        async fn a_console_that_has_gone_without_a_word_is_noticed() -> TestResult {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let request = WsRequest {
                url: format!("ws://{}/", listener.local_addr()?),
                headers: Vec::new(),
            };
            let connector = TungsteniteConnector::new();
            let console = async {
                let (guest, _) = listener.accept().await?;
                accept_async(guest).await.map_err(std::io::Error::other)
            };
            let (stream, console) = tokio::join!(connector.connect(request), console);
            let (mut stream, mut console) = (stream?, console?);
            // From here on nothing comes any more, so the clock runs by itself.
            tokio::time::pause();
            let begun = tokio::time::Instant::now();
            let heard = stream.recv().await;
            assert!(matches!(heard, Err(UnifiError::WebSocket(_))), "{heard:?}");
            assert_eq!(begun.elapsed().as_secs(), 30);
            // It was asked first.
            tokio::time::resume();
            let question = console.next().await.ok_or("nothing")??;
            assert!(matches!(question, Message::Ping(_)), "{question:?}");
            Ok(())
        }

        #[test]
        fn the_connector_offers_the_ring_provider_defaults() -> Result<(), rustls::Error> {
            let tls = TungsteniteConnector::new().tls?;
            let provider = tls.crypto_provider();
            let groups: Vec<_> = provider.kx_groups.iter().map(|g| g.name()).collect();
            let ring_groups: Vec<_> = rustls::crypto::ring::DEFAULT_KX_GROUPS
                .iter()
                .map(|g| g.name())
                .collect();
            assert_eq!(groups, ring_groups);
            assert_eq!(
                provider.cipher_suites,
                rustls::crypto::ring::DEFAULT_CIPHER_SUITES
            );
            Ok(())
        }

        #[test]
        fn the_verifier_accepts_the_signature_schemes_of_the_connector_provider()
        -> Result<(), rustls::Error> {
            let provider_schemes = TungsteniteConnector::new()
                .tls?
                .crypto_provider()
                .signature_verification_algorithms
                .supported_schemes();
            let schemes = NoVerify::new().supported_verify_schemes();
            assert_ne!(schemes, Vec::<rustls::SignatureScheme>::new());
            assert_eq!(schemes, provider_schemes);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_ws_request_carries_cookie() {
        let console = Console::unifi_os("10.0.0.1");
        let mut session = Session::new();
        session.ingest_response_headers([("set-cookie", "TOKEN=h.p.s; Path=/")]);
        let req = WsRequest::network_events(&console, "default", &session);
        assert_eq!(
            req.url,
            "wss://10.0.0.1:443/proxy/network/wss/s/default/events"
        );
        let cookie = req
            .headers
            .iter()
            .find(|(k, _)| k == "Cookie")
            .map(|(_, v)| v.as_str());
        assert!(cookie.unwrap().contains("TOKEN="));
    }

    #[test]
    fn access_ws_request_carries_bearer() {
        let cfg = AccessConfig::new("nas", "TOK");
        let req = WsRequest::access_notifications(&cfg);
        assert_eq!(
            req.url,
            "wss://nas:12445/api/v1/developer/devices/notifications"
        );
        assert_eq!(
            req.headers,
            vec![("Authorization".to_string(), "Bearer TOK".to_string())]
        );
    }

    /// The key of a console opens the stream as well, without any cookie.
    #[test]
    fn network_ws_request_carries_the_key() {
        let session = Session::from_api_key("the-key");
        let request = WsRequest::network_events(&Console::unifi_os("h"), "default", &session);
        let key = ("X-API-KEY".to_string(), "the-key".to_string());
        assert_eq!(request.headers, [key]);
        assert!(!format!("{request:?}").contains("the-key"));
    }

    #[test]
    fn protect_ws_request_url() {
        let req = WsRequest::protect_updates(&Console::unifi_os("h"), &Session::new());
        assert_eq!(req.url, "wss://h:443/proxy/protect/ws/updates");
    }

    #[test]
    fn what_is_printed_of_a_message_is_how_long_it_is() {
        for (message, expected) in [
            (WsMessage::Text("Kestrel".to_owned()), "Text(7 bytes)"),
            (WsMessage::Binary(vec![77, 78]), "Binary(2 bytes)"),
            (WsMessage::Ping(vec![77]), "Ping(1 bytes)"),
            (WsMessage::Close, "Close"),
        ] {
            assert_eq!(format!("{message:?}"), expected);
        }
    }

    #[tokio::test]
    async fn pump_forwards_data_and_counts_per_pillar() {
        let metrics = Arc::new(Metrics::new());
        let conn = Box::new(MockWsConnection::new(vec![
            WsMessage::Text("a".into()),
            WsMessage::Binary(vec![1, 2]),
            WsMessage::Pong(vec![]),
        ]));
        let (tx, mut rx) = mpsc::channel(8);
        let pump = EventPump::new(Arc::clone(&metrics));
        let n = pump.run(conn, Pillar::Protect, tx).await.unwrap();
        assert_eq!(n, 2); // pong is not data
        assert_eq!(rx.recv().await, Some(WsMessage::Text("a".into())));
        assert_eq!(rx.recv().await, Some(WsMessage::Binary(vec![1, 2])));
        assert!(
            metrics
                .render_prometheus()
                .contains("unifi_ws_events_total{pillar=\"protect\"} 2")
        );
    }

    #[tokio::test]
    async fn pump_answers_ping_with_pong() {
        let metrics = Arc::new(Metrics::new());
        let conn = MockWsConnection::new(vec![WsMessage::Ping(vec![9])]);
        let sent = conn.sent_handle();
        let (tx, _rx) = mpsc::channel(8);
        let pump = EventPump::new(metrics);
        pump.run(Box::new(conn), Pillar::Network, tx).await.unwrap();
        assert_eq!(sent.lock().as_slice(), &[WsMessage::Pong(vec![9])]);
    }

    #[tokio::test]
    async fn access_notifications_decode_intercom_call() {
        let metrics = Arc::new(Metrics::new());
        let frame = r#"{"event":"access.remote_view","data":{"door":{"name":"Front door"}}}"#;
        let conn = Box::new(MockWsConnection::new(vec![
            WsMessage::Text(frame.into()),
            WsMessage::Text("garbage".into()),
        ]));
        let (tx, mut rx) = mpsc::channel(8);
        let pump = EventPump::new(Arc::clone(&metrics));
        let n = pump.access_notifications(conn, tx).await.unwrap();
        assert_eq!(n, 1); // garbage skipped
        let note = rx.recv().await.unwrap();
        assert!(note.is_intercom_call());
        assert_eq!(note.door_name.as_deref(), Some("Front door"));
        // both text frames were counted as ws events even though one didn't parse
        assert!(
            metrics
                .render_prometheus()
                .contains("unifi_ws_events_total{pillar=\"access\"} 2")
        );
    }

    #[tokio::test]
    async fn mock_connector_records_request_and_yields_connection() {
        let connector = MockWsConnector::new(vec![vec![WsMessage::Text("x".into())]]);
        let req = WsRequest::access_notifications(&AccessConfig::new("h", "T"));
        let conn = connector.connect(req.clone()).await.unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let pump = EventPump::new(Arc::new(Metrics::new()));
        pump.run(conn, Pillar::Access, tx).await.unwrap();
        assert_eq!(rx.recv().await, Some(WsMessage::Text("x".into())));
        assert_eq!(connector.requests(), vec![req]);
    }

    #[test]
    fn real_connector_constructs() {
        // Build the real connector (exercises the rustls dangerous config path);
        // an actual connect needs a live console, covered by integration only.
        let _c = TungsteniteConnector::new();
    }
}

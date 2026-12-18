// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! The async SysAP client: real REST + WebSocket I/O over the tested cores.
//!
//! Everything network-shaped lives here and nowhere else. The request shapes,
//! event parsing, state cache and metrics are all pure and tested in their own
//! modules; this module wires them to `reqwest` (REST) and `tokio-tungstenite`
//! (the live WebSocket), so the untestable surface is as thin as possible. The
//! WebSocket read loop ([`run_event_loop`]) is generic over the stream, so the
//! live-update path is exercised in tests with an in-memory message stream.

use std::sync::Arc;
use std::time::Instant;

use futures_util::{Stream, StreamExt as _};
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use cave_home_free_home::{ChannelId, DatapointId, DeviceSerial, SysAp};

use crate::config::ClientConfig;
use crate::device::Device;
use crate::error::{FreeAtHomeError, Result};
use crate::event::{FreeAtHomeEvent, parse_ws_frame};
use crate::metrics::Metrics;
use crate::model::{ConfigurationResponse, DeviceListResponse};
use crate::rest::{HttpMethod, RestRequest};

/// A connected (or connectable) free@home System Access Point client.
#[derive(Clone)]
pub struct FreeAtHomeClient {
    http: reqwest::Client,
    config: ClientConfig,
    metrics: Arc<Metrics>,
    /// The resolved SysAP UUID (datapoint/device paths are addressed by it).
    /// Seeded from the config override, otherwise learned from the first
    /// devicelist/configuration response. Shared across clones.
    sysap_uuid: Arc<std::sync::Mutex<Option<String>>>,
}

impl FreeAtHomeClient {
    /// Build a client from a connection config.
    ///
    /// Honours [`ClientConfig::insecure_tls`] for REST by accepting a
    /// self-signed SysAP certificate.
    pub fn new(config: ClientConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .danger_accept_invalid_certs(config.insecure_tls())
            .build()
            .map_err(|e| FreeAtHomeError::Http(e.to_string()))?;
        let seed = config.sysap_uuid().map(ToString::to_string);
        Ok(Self {
            http,
            config,
            metrics: Arc::new(Metrics::new()),
            sysap_uuid: Arc::new(std::sync::Mutex::new(seed)),
        })
    }

    /// The connection config.
    pub const fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// The shared metrics registry.
    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// The `Authorization` header this client sends, if using Basic auth.
    pub fn authorization_header(&self) -> Option<String> {
        self.config.auth().basic_auth_header_value()
    }

    /// Issue one REST request and return the response body.
    pub async fn send_rest(&self, request: RestRequest) -> Result<String> {
        let url = request.url(&self.config.rest_base_url());
        let mut builder = match request.method() {
            HttpMethod::Get => self.http.get(url),
            HttpMethod::Put => {
                let body = request.body().unwrap_or_default().to_string();
                self.http.put(url).body(body)
            }
        };
        if let Some(auth) = self.authorization_header() {
            builder = builder.header(reqwest::header::AUTHORIZATION, auth);
        }

        let start = Instant::now();
        let response = builder.send().await.map_err(|e| {
            self.metrics.record_error();
            FreeAtHomeError::Http(e.to_string())
        })?;
        let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.metrics.observe_latency_ms(elapsed);

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            self.metrics.record_auth_failure();
            return Err(FreeAtHomeError::Auth(format!(
                "SysAP rejected credentials ({status})"
            )));
        }
        if !status.is_success() {
            self.metrics.record_error();
            return Err(FreeAtHomeError::Http(format!("SysAP returned {status}")));
        }
        response
            .text()
            .await
            .map_err(|e| FreeAtHomeError::Http(e.to_string()))
    }

    /// Fetch the full SysAP configuration tree.
    pub async fn configuration(&self) -> Result<ConfigurationResponse> {
        let response =
            ConfigurationResponse::parse(&self.send_rest(RestRequest::Configuration).await?)?;
        if let Some((uuid, _)) = response.first_sysap() {
            self.cache_uuid(uuid);
        }
        Ok(response)
    }

    /// Discover every device the SysAP exposes.
    ///
    /// Fetches the configuration tree and projects it (via the brain's topology
    /// parser) into one typed [`Device`] per in-scope channel — actuators and
    /// sensors alike — each carrying its function, room and last-reported state.
    pub async fn discover(&self) -> Result<Vec<Device>> {
        let raw = self.send_rest(RestRequest::Configuration).await?;
        let sysap =
            SysAp::parse_get_all(&raw).map_err(|e| FreeAtHomeError::Domain(e.to_string()))?;
        self.cache_uuid(&sysap.id);
        Ok(crate::discovery::discover(&sysap))
    }

    /// Fetch the device list.
    pub async fn device_list(&self) -> Result<DeviceListResponse> {
        let response = DeviceListResponse::parse(&self.send_rest(RestRequest::DeviceList).await?)?;
        if let Some(uuid) = response.0.keys().next() {
            self.cache_uuid(uuid);
        }
        Ok(response)
    }

    /// The SysAP UUID datapoint/device paths are addressed by.
    ///
    /// Returns the pinned/cached UUID, otherwise fetches `devicelist` to learn
    /// it (the response's top-level key) and caches it. Errors if the SysAP
    /// reports no installation.
    pub async fn sysap_uuid(&self) -> Result<String> {
        if let Some(uuid) = self.cached_uuid() {
            return Ok(uuid);
        }
        self.device_list().await?;
        self.cached_uuid().ok_or_else(|| {
            FreeAtHomeError::Domain("SysAP returned no System Access Point UUID".to_string())
        })
    }

    /// Read the cached UUID, if known.
    fn cached_uuid(&self) -> Option<String> {
        // The cache is a plain Option<String>; a poisoned lock still holds a
        // consistent value, so recover rather than panic.
        self.sysap_uuid
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Cache the learned UUID (first writer wins; refreshes are idempotent).
    fn cache_uuid(&self, uuid: &str) {
        let mut guard = self
            .sysap_uuid
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_none() {
            *guard = Some(uuid.to_string());
        }
    }

    /// Fetch one device's detail document.
    pub async fn device(&self, serial: DeviceSerial) -> Result<String> {
        let uuid = self.sysap_uuid().await?;
        self.send_rest(RestRequest::device(uuid, serial)).await
    }

    /// Read one datapoint's current wire value.
    pub async fn get_datapoint(
        &self,
        serial: DeviceSerial,
        channel: ChannelId,
        datapoint: DatapointId,
    ) -> Result<String> {
        let uuid = self.sysap_uuid().await?;
        self.send_rest(RestRequest::get_datapoint(uuid, serial, channel, datapoint))
            .await
    }

    /// Write a value to one input datapoint.
    pub async fn set_datapoint(
        &self,
        serial: DeviceSerial,
        channel: ChannelId,
        datapoint: DatapointId,
        value: impl Into<String>,
    ) -> Result<()> {
        let uuid = self.sysap_uuid().await?;
        self.send_rest(RestRequest::set_datapoint(
            uuid, serial, channel, datapoint, value,
        ))
        .await
        .map(|_| ())
    }

    /// Open the live WebSocket, run the read loop, and reconnect with backoff.
    ///
    /// Runs until a fatal error; transient disconnects trigger a backed-off
    /// reconnect. Each datapoint update increments the state-change counter
    /// before `on_event` sees it.
    pub async fn subscribe<F>(&self, mut on_event: F) -> Result<()>
    where
        F: FnMut(FreeAtHomeEvent),
    {
        let mut backoff = crate::reconnect::Backoff::new(
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(60),
        );
        loop {
            match self.connect_stream().await {
                Ok(stream) => {
                    backoff.reset();
                    self.metrics.set_connected(true);
                    let metrics = Arc::clone(&self.metrics);
                    let result = run_event_loop(stream, |ev| {
                        if ev.as_datapoint_update().is_some() {
                            metrics.inc_state_changes();
                        }
                        on_event(ev);
                    })
                    .await;
                    self.metrics.set_connected(false);
                    result?;
                }
                Err(e) => {
                    self.metrics.record_reconnect();
                    tracing::warn!(error = %e, "free@home WebSocket connect failed; backing off");
                    tokio::time::sleep(backoff.next_delay()).await;
                }
            }
        }
    }

    /// Establish the authenticated WebSocket stream.
    async fn connect_stream(
        &self,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    > {
        let mut request = self
            .config
            .ws_url()
            .as_str()
            .into_client_request()
            .map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))?;
        if let Some(auth) = self.authorization_header() {
            let value = HeaderValue::from_str(&auth)
                .map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))?;
            request.headers_mut().insert(AUTHORIZATION, value);
        }

        let connector = if self.config.insecure_tls() {
            Some(Connector::Rustls(insecure_rustls_config()?))
        } else {
            None
        };

        let (stream, _response) =
            tokio_tungstenite::connect_async_tls_with_config(request, None, false, connector)
                .await
                .map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))?;
        Ok(stream)
    }
}

/// Drive a WebSocket message stream, decoding text frames into events.
///
/// Generic over the stream so the live-update path is unit-testable. Stops on a
/// `Close` frame or when the stream ends; non-text frames are ignored.
pub async fn run_event_loop<S, F>(mut stream: S, mut on_event: F) -> Result<()>
where
    S: Stream<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    F: FnMut(FreeAtHomeEvent),
{
    while let Some(message) = stream.next().await {
        let message = message.map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))?;
        match message {
            Message::Text(text) => {
                for event in parse_ws_frame(&text)? {
                    on_event(event);
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    Ok(())
}

/// A rustls config that accepts any server certificate.
///
/// For LAN SysAPs that ship a self-signed certificate; gated behind
/// [`ClientConfig::insecure_tls`]. Certificate pinning is the future hardening.
fn insecure_rustls_config() -> Result<Arc<rustls::ClientConfig>> {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::crypto::CryptoProvider;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, SignatureScheme};

    #[derive(Debug)]
    struct AcceptAny(Arc<CryptoProvider>);

    impl ServerCertVerifier for AcceptAny {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> std::result::Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    let provider = ring_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The crypto provider every rustls configuration of this crate is built
/// with: the ring provider of rustls.
///
/// rustls marks this constructor as deprecated since 0.23.48 ("no support for
/// post-quantum algorithms") and has no other constructor for the ring
/// provider before 0.24, where the provider moves to a crate of its own.
#[expect(
    deprecated,
    reason = "the only constructor of the ring provider in rustls 0.23"
)]
fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthMethod;
    use crate::config::ClientConfig;
    use crate::event::FreeAtHomeEvent;
    use futures_util::stream;
    use tokio_tungstenite::tungstenite::Message;

    fn config() -> ClientConfig {
        ClientConfig::new("192.168.1.10", AuthMethod::basic("user", "pass"))
    }

    #[test]
    fn the_insecure_tls_config_offers_the_ring_provider_defaults() -> Result<()> {
        let config = insecure_rustls_config()?;
        let provider = config.crypto_provider();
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
    fn client_builds_from_config() {
        let client = FreeAtHomeClient::new(config()).expect("client");
        assert_eq!(client.config().host(), "192.168.1.10");
    }

    #[test]
    fn client_exposes_authorization_header() {
        let client = FreeAtHomeClient::new(config()).expect("client");
        assert_eq!(
            client.authorization_header(),
            Some("Basic dXNlcjpwYXNz".to_string())
        );
    }

    #[tokio::test]
    async fn event_loop_dispatches_parsed_events() {
        let frame = r#"{ "u": { "datapoints": { "ABB700C12345/ch0000/odp0000": "1" } } }"#;
        let messages = vec![
            Ok(Message::Text(frame.to_string())),
            Ok(Message::Close(None)),
        ];
        let s = stream::iter(messages);
        let mut got = Vec::new();
        run_event_loop(s, |ev| got.push(ev)).await.expect("loop ok");
        assert_eq!(got.len(), 1);
        assert!(matches!(got[0], FreeAtHomeEvent::DatapointUpdate(_)));
    }

    #[tokio::test]
    async fn event_loop_ignores_non_text_frames() {
        let messages = vec![Ok(Message::Ping(Vec::new())), Ok(Message::Close(None))];
        let s = stream::iter(messages);
        let mut count = 0usize;
        run_event_loop(s, |_| count += 1).await.expect("loop ok");
        assert_eq!(count, 0);
    }
}

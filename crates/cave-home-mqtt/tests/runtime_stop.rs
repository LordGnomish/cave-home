//! Stopping a server and its listeners. Compiled only with `--features
//! runtime`.
//!
//! `Server::stop` ends what the `serve_*` calls began: no new network
//! connection is taken, every open one is closed, and when it returns the
//! ports are free and no task of the server is left.
//!
//! What a client sees: a 5.0 client is sent DISCONNECT with Reason Code
//! 0x8B, "Server shutting down" (5.0 §3.14.2.1), and then its connection
//! ends. In 3.1.1 only a client sends DISCONNECT (3.1.1 §3.14), so a 3.1.1
//! client's connection ends without a packet. A connection that has not
//! been answered with a CONNACK is sent nothing in either version: "A
//! Server MUST NOT send a DISCONNECT until after it has sent a CONNACK with
//! Reason Code of less than 0x80" (5.0 `[MQTT-3.14.0-1]`).
//!
//! The Will of a client whose connection the server closes is published
//! (5.0 §3.1.2.5, 3.1.1 §3.1.2.5) once the connection is closed. All
//! connections are closed together, so no client is sent the Will of
//! another one on the way out.
//!
//! No test here expects anything to happen quickly: every wait has the
//! upper bound [`WAIT`], and where time is measured only a lower bound is
//! asserted.
#![cfg(feature = "runtime")]

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::tls::acceptor_from_pem;
use futures_util::{SinkExt, StreamExt};
use std::future::Future;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

const MIB: usize = 1024 * 1024;

/// DISCONNECT, Remaining Length 2, Reason Code 0x8B, Property Length 0 (5.0
/// §3.14).
const SERVER_SHUTTING_DOWN: [u8; 4] = [0xe0, 0x02, 0x8b, 0x00];

/// PINGREQ and PINGRESP, the same in both versions (§3.12, §3.13).
const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];

/// Take `step`, or fail the test when it is not done within [`WAIT`].
async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

// ---- packets ----------------------------------------------------------------------

/// A control packet: first header byte, the Remaining Length in the
/// variable-length encoding (5.0 §1.5.5, 3.1.1 §2.2.3), then the body.
fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut left = body.len();
    loop {
        let mut digit = u8::try_from(left % 128).unwrap_or(0);
        left /= 128;
        if left > 0 {
            digit |= 0x80;
        }
        out.push(digit);
        if left == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

/// A length-prefixed field (5.0 §1.5.4, 3.1.1 §1.5.3).
fn field(bytes: &[u8]) -> Vec<u8> {
    let mut out = u16::try_from(bytes.len())
        .unwrap_or(u16::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(bytes);
    out
}

/// The protocol version a client speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Version {
    V5,
    V311,
}

impl Version {
    /// An empty property block where 5.0 has one, nothing in 3.1.1.
    const fn no_properties(self) -> &'static [u8] {
        match self {
            Self::V5 => &[0x00],
            Self::V311 => &[],
        }
    }

    /// CONNECT with Clean Start (a clean session), Keep Alive 0 and a Will
    /// on the topic "gone/<client identifier>" at `QoS` 0 (§3.1).
    fn connect(self, client_id: &str) -> Vec<u8> {
        let level = match self {
            Self::V5 => 0x05,
            Self::V311 => 0x04,
        };
        let mut body = field(b"MQTT");
        body.extend_from_slice(&[level, 0x06, 0x00, 0x00]);
        body.extend_from_slice(self.no_properties());
        body.extend(field(client_id.as_bytes()));
        body.extend_from_slice(self.no_properties());
        body.extend(field(format!("gone/{client_id}").as_bytes()));
        body.extend(field(b"lost"));
        packet(0x10, &body)
    }

    /// SUBSCRIBE to `filter` at `QoS` 0, packet identifier 1 (§3.8).
    fn subscribe(self, filter: &str) -> Vec<u8> {
        let mut body = vec![0x00, 0x01];
        body.extend_from_slice(self.no_properties());
        body.extend(field(filter.as_bytes()));
        body.push(0x00);
        packet(0x82, &body)
    }

    /// PUBLISH at `QoS` 0 (§3.3).
    fn publish(self, topic: &str, payload: &[u8]) -> Vec<u8> {
        let mut body = field(topic.as_bytes());
        body.extend_from_slice(self.no_properties());
        body.extend_from_slice(payload);
        packet(0x30, &body)
    }

    /// What a client of this version is sent when the server stops.
    const fn farewell(self) -> Option<&'static [u8]> {
        match self {
            Self::V5 => Some(&SERVER_SHUTTING_DOWN),
            Self::V311 => None,
        }
    }
}

// ---- connections ------------------------------------------------------------------

/// One whole control packet as raw bytes, or `None` at the end of the
/// stream.
async fn read_frame<R: AsyncRead + Unpin>(stream: &mut R) -> Result<Option<Vec<u8>>, TestError> {
    let mut frame = vec![0_u8];
    match stream.read_exact(&mut frame).await {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let mut remaining = 0_usize;
    let mut shift = 0_u32;
    loop {
        let digit = stream.read_u8().await?;
        frame.push(digit);
        remaining |= usize::from(digit & 0x7f) << shift;
        if digit & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 21 {
            return Err("Remaining Length of more than four bytes".into());
        }
    }
    let start = frame.len();
    frame.resize(start + remaining, 0);
    stream.read_exact(&mut frame[start..]).await?;
    Ok(Some(frame))
}

/// The listener a client connects to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listener {
    Tcp,
    Tls,
    Ws,
}

/// Every listener with every version.
const CLIENTS: [(Listener, Version); 6] = [
    (Listener::Tcp, Version::V5),
    (Listener::Tcp, Version::V311),
    (Listener::Tls, Version::V5),
    (Listener::Tls, Version::V311),
    (Listener::Ws, Version::V5),
    (Listener::Ws, Version::V311),
];

/// A client's end of a connection to one of the listeners.
enum Link {
    Tcp(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    Ws(Box<WebSocketStream<TcpStream>>),
}

impl Link {
    /// Send bytes as they are; over WebSocket in one binary message.
    async fn send(&mut self, bytes: &[u8]) -> TestResult {
        within("sending", async {
            match self {
                Self::Tcp(stream) => stream.write_all(bytes).await?,
                Self::Tls(stream) => {
                    stream.write_all(bytes).await?;
                    stream.flush().await?;
                }
                Self::Ws(ws) => ws.send(Message::Binary(bytes.to_vec())).await?,
            }
            Ok(())
        })
        .await?
    }

    /// The next packet from the server, or `None` once it has ended the
    /// connection in an orderly way: the end of the stream, over TLS after
    /// its closing message, over WebSocket a Close frame.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, TestError> {
        within("the next packet from the server", async {
            match self {
                Self::Tcp(stream) => read_frame(stream).await,
                Self::Tls(stream) => read_frame(stream).await,
                Self::Ws(ws) => match ws.next().await {
                    Some(Ok(Message::Binary(bytes))) => Ok(Some(bytes)),
                    Some(Ok(Message::Close(_))) => Ok(None),
                    Some(Ok(other)) => Err(format!("unexpected message {other:?}").into()),
                    Some(Err(error)) => Err(error.into()),
                    None => Err("the WebSocket ended without a Close frame".into()),
                },
            }
        })
        .await?
    }

    /// The first header byte of the next packet must be `first`.
    async fn expect(&mut self, first: u8) -> TestResult {
        let frame = self.next().await?;
        let received = frame.as_ref().and_then(|frame| frame.first()).copied();
        assert_eq!(received, Some(first), "the server sent {received:02x?}");
        Ok(())
    }

    /// What the server sends from here on until it ends the connection.
    async fn rest(&mut self) -> Result<Vec<Vec<u8>>, TestError> {
        let mut packets = Vec::new();
        while let Some(packet) = self.next().await? {
            packets.push(packet);
        }
        Ok(packets)
    }
}

// ---- the server -------------------------------------------------------------------

/// A server with its three listeners, each `serve_*` call in a task of its
/// own.
struct Served {
    server: Arc<Server>,
    addresses: [SocketAddr; 3],
    calls: Vec<JoinHandle<io::Result<()>>>,
    connector: TlsConnector,
}

/// A broker that anyone may use.
fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

impl Served {
    async fn start(server: Server) -> Result<Self, TestError> {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
        let acceptor = acceptor_from_pem(&cert.cert.pem(), &cert.key_pair.serialize_pem())?;
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(cert.cert.der().to_vec()))?;
        let provider = Arc::clone(acceptor.config().crypto_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();

        let tcp = TcpListener::bind("127.0.0.1:0").await?;
        let tls = TcpListener::bind("127.0.0.1:0").await?;
        let ws = TcpListener::bind("127.0.0.1:0").await?;
        let addresses = [tcp.local_addr()?, tls.local_addr()?, ws.local_addr()?];
        let server = Arc::new(server);
        let (on_tcp, on_tls, on_ws) = (server.clone(), server.clone(), server.clone());
        let calls = vec![
            tokio::spawn(async move { on_tcp.serve_tcp(tcp).await }),
            tokio::spawn(async move { on_tls.serve_tls(tls, acceptor).await }),
            tokio::spawn(async move { on_ws.serve_ws(ws).await }),
        ];
        Ok(Self {
            server,
            addresses,
            calls,
            connector: TlsConnector::from(Arc::new(config)),
        })
    }

    const fn address(&self, listener: Listener) -> SocketAddr {
        let [tcp, tls, ws] = self.addresses;
        match listener {
            Listener::Tcp => tcp,
            Listener::Tls => tls,
            Listener::Ws => ws,
        }
    }

    /// A new network connection, before CONNECT.
    async fn link(&self, listener: Listener) -> Result<Link, TestError> {
        let address = self.address(listener);
        let tcp = TcpStream::connect(address).await?;
        match listener {
            Listener::Tcp => Ok(Link::Tcp(tcp)),
            Listener::Tls => {
                let name = ServerName::try_from("localhost")?;
                let tls = self.connector.connect(name, tcp).await?;
                Ok(Link::Tls(Box::new(tls)))
            }
            Listener::Ws => {
                let url = format!("ws://{address}/mqtt");
                let (ws, _response) = tokio_tungstenite::client_async(url, tcp).await?;
                Ok(Link::Ws(Box::new(ws)))
            }
        }
    }

    /// A client whose CONNECT has been accepted.
    async fn client(
        &self,
        listener: Listener,
        version: Version,
        client_id: &str,
    ) -> Result<Link, TestError> {
        let mut link = within("a connection", self.link(listener)).await??;
        link.send(&version.connect(client_id)).await?;
        link.expect(0x20).await?;
        Ok(link)
    }

    /// The server has stopped: every `serve_*` call has returned without an
    /// error, and each of the three ports can be bound again.
    async fn expect_stopped(self) -> TestResult {
        for call in self.calls {
            within("the end of a serve call", call).await???;
        }
        for address in self.addresses {
            TcpListener::bind(address).await?;
        }
        Ok(())
    }
}

/// Wait until the runtime of the test has no more than `count` tasks.
async fn expect_tasks(count: usize) -> TestResult {
    within("the end of every task of the server", async {
        while Handle::current().metrics().num_alive_tasks() > count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

// ---- tests ------------------------------------------------------------------------

#[tokio::test]
async fn a_stop_closes_every_connection_of_every_listener() -> TestResult {
    let tasks = Handle::current().metrics().num_alive_tasks();
    let served = Served::start(Server::new(open_broker())).await?;
    let mut clients = Vec::new();
    for (listener, version) in CLIENTS {
        let name = format!("{listener:?}-{version:?}");
        let mut link = served.client(listener, version, &name).await?;
        // Every client is subscribed to the Wills of all of them.
        link.send(&version.subscribe("gone/#")).await?;
        link.expect(0x90).await?;
        clients.push((name, version, link));
    }

    within("the stop", served.server.stop()).await?;

    // A 5.0 client is told, a 3.1.1 client is not, and nobody is sent the
    // Will of another client.
    for (name, version, mut link) in clients {
        let farewell: Vec<Vec<u8>> = version.farewell().map(<[u8]>::to_vec).into_iter().collect();
        assert_eq!(link.rest().await?, farewell, "{name}");
    }
    served.expect_stopped().await?;
    expect_tasks(tasks).await
}

#[tokio::test]
async fn when_a_stop_has_returned_the_ports_are_free() -> TestResult {
    let served = Served::start(Server::new(open_broker())).await?;
    let addresses = served.addresses;
    // The connections are still open on the side of the clients.
    let _tcp = served
        .client(Listener::Tcp, Version::V311, "lamp-1")
        .await?;
    let _tls = served.client(Listener::Tls, Version::V5, "lamp-2").await?;
    let _ws = served.client(Listener::Ws, Version::V5, "lamp-3").await?;

    within("the stop", served.server.stop()).await?;

    // At once, without a wait.
    for address in addresses {
        TcpListener::bind(address).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_stop_does_not_wait_for_a_connection_without_connect() -> TestResult {
    let tasks = Handle::current().metrics().num_alive_tasks();
    // The wait for a CONNECT would last an hour.
    let server = Server::new(open_broker()).with_connect_timeout(Duration::from_secs(3600));
    let served = Served::start(server).await?;
    // Connections that have not sent a byte: neither a TLS handshake nor a
    // WebSocket upgrade has begun.
    let mut silent = Vec::new();
    for address in served.addresses {
        silent.push(TcpStream::connect(address).await?);
    }
    // Connections that have sent half a CONNECT.
    let mut begun = Vec::new();
    for listener in [Listener::Tcp, Listener::Tls, Listener::Ws] {
        let mut link = within("a connection", served.link(listener)).await??;
        let connect = Version::V5.connect("half");
        link.send(&connect[..connect.len() / 2]).await?;
        begun.push((listener, link));
    }
    // The connections above have been accepted once these later ones are
    // answered.
    for listener in [Listener::Tcp, Listener::Tls, Listener::Ws] {
        served.client(listener, Version::V5, "later").await?;
    }

    within("the stop", served.server.stop()).await?;

    // Nothing is sent before a CONNACK (5.0 [MQTT-3.14.0-1]). How the end
    // of the connection shows is up to the system: half a CONNECT that was
    // not read may end it with a reset.
    for mut stream in silent {
        let mut rest = Vec::new();
        let _ = within("the end", stream.read_to_end(&mut rest)).await?;
        assert_eq!(rest, [0_u8; 0]);
    }
    for (listener, mut link) in begun {
        let packet = link.next().await.unwrap_or(None);
        assert_eq!(packet, None, "{listener:?}");
    }
    served.expect_stopped().await?;
    expect_tasks(tasks).await
}

#[tokio::test]
async fn a_client_that_does_not_read_holds_a_stop_up_for_the_close_timeout_only() -> TestResult {
    const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
    let tasks = Handle::current().metrics().num_alive_tasks();
    let server = Server::new(open_broker()).with_close_timeout(CLOSE_TIMEOUT);
    let served = Served::start(server).await?;
    // Six clients subscribe and then do not read 12 messages of 1 MiB: less
    // than waits for a connection at most, more than its socket takes.
    let mut silent = Vec::new();
    for (listener, version) in CLIENTS {
        let name = format!("{listener:?}-{version:?}");
        let mut link = served.client(listener, version, &name).await?;
        link.send(&version.subscribe("data")).await?;
        link.expect(0x90).await?;
        silent.push(link);
    }
    let mut publisher = served
        .client(Listener::Tcp, Version::V5, "publisher")
        .await?;
    let message = Version::V5.publish("data", &vec![0x5a; MIB]);
    for _ in 0..12 {
        publisher.send(&message).await?;
    }
    // Every message has reached the broker when the PINGREQ is answered.
    publisher.send(&PINGREQ).await?;
    assert_eq!(publisher.next().await?.as_deref(), Some(&PINGRESP[..]));

    let begun = Instant::now();
    within("the stop", served.server.stop()).await?;
    // Their writers had the close timeout, all at the same time.
    assert!(begun.elapsed() >= CLOSE_TIMEOUT, "{:?}", begun.elapsed());

    // The client that reads has its DISCONNECT.
    assert_eq!(publisher.rest().await?, [SERVER_SHUTTING_DOWN]);
    served.expect_stopped().await?;
    expect_tasks(tasks).await?;
    drop(silent);
    Ok(())
}

#[tokio::test]
async fn a_stopped_server_takes_no_connection() -> TestResult {
    let served = Served::start(Server::new(open_broker())).await?;
    let server = served.server.clone();
    // Two stops at the same time, and a third one afterwards.
    within("two stops", async {
        tokio::join!(server.stop(), server.stop())
    })
    .await?;
    within("a third stop", server.stop()).await?;
    let addresses = served.addresses;
    for address in addresses {
        assert!(TcpStream::connect(address).await.is_err(), "{address}");
    }
    served.expect_stopped().await?;

    // A listener that is given to it now is closed again.
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    within("a serve call after the stop", server.serve_tcp(listener)).await??;
    TcpListener::bind(address).await?;
    Ok(())
}

#[tokio::test]
async fn a_server_without_a_listener_stops() -> TestResult {
    let server = Server::new(open_broker());
    within("the stop", server.stop()).await
}

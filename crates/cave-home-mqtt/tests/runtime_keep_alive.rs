//! Keep Alive on the listeners. Compiled only with `--features runtime`.
//!
//! A CONNECT names a Keep Alive in seconds. "If the Keep Alive value is
//! non-zero and the Server does not receive an MQTT Control Packet from the
//! Client within one and a half times the Keep Alive time period, it MUST
//! close the Network Connection to the Client as if the network had failed"
//! (5.0 §3.1.2.10 `[MQTT-3.1.2-22]`; 3.1.1 §3.1.2.10 `[MQTT-3.1.2-24]` says
//! the same of "a Control Packet" and "MUST disconnect"). "A Keep Alive
//! value of 0 has the effect of turning off the Keep Alive mechanism" (5.0
//! §3.1.2.10; 3.1.1 §3.1.2.10 in nearly the same words).
//!
//! As if the network had failed: the Will is published — both standards
//! list "The Client fails to communicate within the Keep Alive time" among
//! the situations for it (5.0 §3.1.2.5, 3.1.1 §3.1.2.5) — and the client
//! identifier can connect again. A 5.0 client is first sent DISCONNECT
//! with Reason Code 0x8D, Keep Alive timeout: "The Connection is closed
//! because no packet has been received for 1.5 times the Keepalive time"
//! (5.0 §3.14.2.1, sent by the Server). In 3.1.1 only a client sends
//! DISCONNECT (3.1.1 §3.14), so a 3.1.1 client's connection is closed
//! without a packet.
//!
//! What counts is a whole control packet of any kind. The beginning of a
//! packet does not, and neither does what a WebSocket carries besides
//! packets. The Keep Alive belongs to the network connection that sent the
//! CONNECT: a connection that takes a session over brings its own.
//!
//! About time. No test here expects anything to happen quickly. That a
//! connection is not closed too early is asserted exactly: one and a half
//! times the Keep Alive is counted from the moment the client began to send
//! its last packet, which is never later than the moment the broker counts
//! from. That a connection is closed at all, or that a packet arrives, is
//! waited for with [`WAIT`]. Where a client has to keep sending in order to
//! stay connected, the test looks at its own clock before it blames the
//! broker ([`Outcome::HeldUp`]).
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019), "3.1.1"
//! the OASIS Standard "MQTT Version 3.1.1" (29 October 2014). The packets
//! are written out in bytes from the packet layouts of those documents.
#![cfg(feature = "runtime")]

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::tls::acceptor_from_pem;
use futures_util::future::try_join_all;
use futures_util::{SinkExt, StreamExt};
use std::future::Future;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Bytes, Message};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step; a broker that stops answering, or does
/// not close a connection it is to close, fails the test instead of hanging
/// it.
const WAIT: Duration = Duration::from_secs(30);

/// The Keep Alive, in seconds, of the clients that are to be closed for
/// their silence, and one and a half times that.
const KEEP_ALIVE: u16 = 1;
const PERIOD: Duration = Duration::from_millis(1500);

/// The Keep Alive, in seconds, of the clients that keep sending, and one
/// and a half times that.
const LONGER_KEEP_ALIVE: u16 = 2;
const LONGER_PERIOD: Duration = Duration::from_secs(3);

/// PINGREQ and PINGRESP are the same two bytes in both versions (5.0 §3.12,
/// §3.13; 3.1.1 §3.12, §3.13).
const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];

/// The DISCONNECT a 5.0 client is sent before the broker closes its
/// connection for a Keep Alive that has run out: Reason Code 0x8D and an
/// empty property block (5.0 §3.14.2.1, §3.14.2.2).
const KEEP_ALIVE_TIMEOUT: [u8; 4] = [0xe0, 0x02, 0x8d, 0x00];

/// The same with Reason Code 0x8E, Session taken over.
const SESSION_TAKEN_OVER: [u8; 4] = [0xe0, 0x02, 0x8e, 0x00];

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

/// A length-prefixed field (5.0 §1.5.4, 3.1.1 §1.5.3): a two-byte
/// big-endian length, then the bytes.
fn field(bytes: &[u8]) -> Vec<u8> {
    let mut out = u16::try_from(bytes.len())
        .unwrap_or(u16::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(bytes);
    out
}

/// What a client puts into its CONNECT, next to Clean Start (a clean
/// session).
#[derive(Clone, Debug)]
struct Hello {
    client_id: String,
    /// The Keep Alive in seconds (5.0 §3.1.2.10, 3.1.1 §3.1.2.10).
    keep_alive: u16,
    /// Will Topic and Will Payload, published at `QoS` 0.
    will: Option<(String, Vec<u8>)>,
}

impl Hello {
    /// A CONNECT with Keep Alive 0 and without a Will.
    fn new(client_id: &str) -> Self {
        Self {
            client_id: client_id.to_owned(),
            keep_alive: 0,
            will: None,
        }
    }

    const fn keep_alive(mut self, seconds: u16) -> Self {
        self.keep_alive = seconds;
        self
    }

    fn will(mut self, topic: &str, message: &[u8]) -> Self {
        self.will = Some((topic.to_owned(), message.to_vec()));
        self
    }
}

/// The protocol version a client speaks. The two differ here in the
/// protocol level and in the property blocks of 5.0, which are all empty:
/// one byte, the Property Length 0 (5.0 §2.2.2.1).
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

    /// CONNECT with Clean Start (5.0 §3.1, 3.1.1 §3.1): protocol name,
    /// protocol level, Connect Flags, then the Keep Alive in two bytes,
    /// most significant first (5.0 §3.1.2.10, 3.1.1 §3.1.2.10).
    fn connect(self, hello: &Hello) -> Vec<u8> {
        let level = match self {
            Self::V5 => 0x05,
            Self::V311 => 0x04,
        };
        let mut flags = 0x02;
        let mut payload = field(hello.client_id.as_bytes());
        if let Some((topic, message)) = &hello.will {
            flags |= 0x04;
            // 5.0 §3.1.3.2: the Will Properties come first.
            payload.extend_from_slice(self.no_properties());
            payload.extend(field(topic.as_bytes()));
            payload.extend(field(message));
        }
        let mut body = field(b"MQTT");
        body.extend_from_slice(&[level, flags]);
        body.extend_from_slice(&hello.keep_alive.to_be_bytes());
        body.extend_from_slice(self.no_properties());
        body.extend(payload);
        packet(0x10, &body)
    }

    /// PUBLISH of "on" at `qos` (5.0 §3.3, 3.1.1 §3.3), as a client sends it
    /// and as a subscriber of the same version receives it at `QoS` 0:
    /// topic name, the packet identifier above `QoS` 0, the payload.
    fn publish_at(self, topic: &str, qos: u8, packet_id: u16) -> Vec<u8> {
        self.publish_of(topic, qos, packet_id, b"on")
    }

    /// PUBLISH of `payload` at `QoS` 0.
    fn publish(self, topic: &str, payload: &[u8]) -> Vec<u8> {
        self.publish_of(topic, 0, 0, payload)
    }

    fn publish_of(self, topic: &str, qos: u8, packet_id: u16, payload: &[u8]) -> Vec<u8> {
        let mut body = field(topic.as_bytes());
        if qos > 0 {
            body.extend_from_slice(&packet_id.to_be_bytes());
        }
        body.extend_from_slice(self.no_properties());
        body.extend_from_slice(payload);
        packet(0x30 | (qos << 1), &body)
    }

    /// SUBSCRIBE to one topic filter at `QoS` 0, packet identifier 1 (5.0
    /// §3.8, 3.1.1 §3.8).
    fn subscribe(self, filter: &str) -> Vec<u8> {
        let mut body = vec![0x00, 0x01];
        body.extend_from_slice(self.no_properties());
        body.extend(field(filter.as_bytes()));
        body.push(0x00);
        packet(0x82, &body)
    }

    /// The SUBACK that grants `QoS` 0 for packet identifier 1 (5.0 §3.9,
    /// 3.1.1 §3.9).
    fn suback(self) -> Vec<u8> {
        let mut body = vec![0x00, 0x01];
        body.extend_from_slice(self.no_properties());
        body.push(0x00);
        packet(0x90, &body)
    }

    /// UNSUBSCRIBE from one topic filter, packet identifier 2 (5.0 §3.10,
    /// 3.1.1 §3.10).
    fn unsubscribe(self, filter: &str) -> Vec<u8> {
        let mut body = vec![0x00, 0x02];
        body.extend_from_slice(self.no_properties());
        body.extend(field(filter.as_bytes()));
        packet(0xa2, &body)
    }
}

// ---- connections ------------------------------------------------------------------

/// One whole control packet as raw bytes, or `None` once the peer has closed
/// the connection.
async fn read_frame<R: AsyncRead + Unpin>(stream: &mut R) -> Result<Option<Vec<u8>>, TestError> {
    let mut frame = vec![0_u8];
    match stream.read_exact(&mut frame).await {
        Ok(_) => {}
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    }
    // Seven bits per byte, least significant group first.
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

/// The client identifier of the client of `version` on `listener`.
fn name_of(listener: Listener, version: Version) -> String {
    format!("{listener:?}-{version:?}").to_lowercase()
}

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
                Self::Ws(ws) => ws.send(Message::Binary(bytes.to_vec().into())).await?,
            }
            Ok(())
        })
        .await?
    }

    /// Send something that is no whole control packet: piece 0 is the fixed
    /// header of a PUBLISH that announces a body of 127 bytes (5.0 §2.1,
    /// 3.1.1 §2.2), every later piece one more byte of that body. Over
    /// WebSocket each is a binary message of its own, and two pieces in
    /// three are no bytes of a packet at all: a Ping (RFC 6455 §5.5.2) and
    /// a binary message without content.
    async fn send_piece(&mut self, number: usize) -> TestResult {
        let piece: &[u8] = if number == 0 { &[0x30, 0x7f] } else { &[0x00] };
        within("sending", async {
            match self {
                Self::Ws(ws) => match number % 3 {
                    1 => ws.send(Message::Ping(Bytes::new())).await?,
                    2 => ws.send(Message::Binary(Bytes::new())).await?,
                    _ => ws.send(Message::Binary(piece.to_vec().into())).await?,
                },
                Self::Tcp(stream) => stream.write_all(piece).await?,
                Self::Tls(stream) => {
                    stream.write_all(piece).await?;
                    stream.flush().await?;
                }
            }
            Ok(())
        })
        .await?
    }

    /// The next packet from the broker as raw bytes, or `None` once it has
    /// closed the connection (over WebSocket: with a Close frame).
    async fn next(&mut self) -> Result<Option<Vec<u8>>, TestError> {
        within("the next packet from the broker", async {
            match self {
                Self::Tcp(stream) => read_frame(stream).await,
                Self::Tls(stream) => read_frame(stream).await,
                Self::Ws(ws) => match ws.next().await {
                    Some(Ok(Message::Binary(bytes))) => Ok(Some(bytes.to_vec())),
                    Some(Ok(Message::Close(_))) => Ok(None),
                    Some(Ok(other)) => Err(format!("unexpected message {other:?}").into()),
                    Some(Err(error)) => Err(error.into()),
                    None => Err("the WebSocket ended without a Close frame".into()),
                },
            }
        })
        .await?
    }

    /// The broker's next packet must be exactly `expected`; `what` names it
    /// in the failure.
    async fn expect(&mut self, what: &str, expected: &[u8]) -> TestResult {
        let frame = self.next().await?;
        assert_eq!(frame.as_deref(), Some(expected), "{what}");
        Ok(())
    }

    /// The broker must close the connection without sending anything more.
    async fn expect_closed(&mut self) -> TestResult {
        assert_eq!(self.next().await?, None);
        Ok(())
    }

    /// PINGREQ must be answered next: the connection is served, and nothing
    /// else was on its way to this client.
    async fn expect_served(&mut self) -> TestResult {
        self.send(&PINGREQ).await?;
        self.expect("PINGRESP", &PINGRESP).await
    }

    /// The broker must give up the network connection altogether, not only
    /// stop sending on it: writing to it fails in the end.
    async fn expect_network_connection_closed(&mut self) -> TestResult {
        within("the end of the network connection", async {
            loop {
                let written = match self {
                    Self::Tcp(stream) => stream.write_all(&PINGREQ).await,
                    Self::Tls(stream) => match stream.write_all(&PINGREQ).await {
                        Ok(()) => stream.flush().await,
                        Err(error) => Err(error),
                    },
                    // Past the Close frame only the socket underneath tells.
                    Self::Ws(ws) => ws.get_mut().write_all(&PINGREQ).await,
                };
                if written.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
    }
}

/// A TCP, a TLS and a WebSocket listener on one broker.
struct Listeners {
    tcp: SocketAddr,
    tls: SocketAddr,
    ws: SocketAddr,
    connector: TlsConnector,
}

/// Serve the three listeners on the calling thread, on a runtime of its
/// own, for as long as the process lives.
fn serve(
    server: &Server,
    tcp: std::net::TcpListener,
    tls: std::net::TcpListener,
    ws: std::net::TcpListener,
    acceptor: TlsAcceptor,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async {
        let (Ok(tcp), Ok(tls), Ok(ws)) = (
            TcpListener::from_std(tcp),
            TcpListener::from_std(tls),
            TcpListener::from_std(ws),
        ) else {
            return;
        };
        let _ = tokio::join!(
            server.serve_tcp(tcp),
            server.serve_tls(tls, acceptor),
            server.serve_ws(ws)
        );
    });
}

/// The three listeners of a server with the default settings, on a broker
/// that anyone may use. They run on a thread and a runtime of their own:
/// the clock of the listeners does not depend on what a test is doing.
async fn listeners() -> Result<Listeners, TestError> {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let server = Server::new(Broker::new(BrokerConfig::default(), auth));

    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let acceptor = acceptor_from_pem(&cert.cert.pem(), &cert.signing_key.serialize_pem())?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert.cert.der().to_vec()))?;
    // The client side uses the crypto provider the listener was given.
    let provider = Arc::clone(acceptor.config().crypto_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();

    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let tls = TcpListener::bind("127.0.0.1:0").await?;
    let ws = TcpListener::bind("127.0.0.1:0").await?;
    let listeners = Listeners {
        tcp: tcp.local_addr()?,
        tls: tls.local_addr()?,
        ws: ws.local_addr()?,
        connector: TlsConnector::from(Arc::new(config)),
    };
    let (tcp, tls, ws) = (tcp.into_std()?, tls.into_std()?, ws.into_std()?);
    std::thread::spawn(move || serve(&server, tcp, tls, ws, acceptor));
    Ok(listeners)
}

impl Listeners {
    /// A new network connection, before CONNECT.
    async fn link(&self, listener: Listener) -> Result<Link, TestError> {
        match listener {
            Listener::Tcp => Ok(Link::Tcp(TcpStream::connect(self.tcp).await?)),
            Listener::Tls => {
                let tcp = TcpStream::connect(self.tls).await?;
                let name = ServerName::try_from("localhost")?;
                let tls = self.connector.connect(name, tcp).await?;
                Ok(Link::Tls(Box::new(tls)))
            }
            Listener::Ws => {
                let tcp = TcpStream::connect(self.ws).await?;
                let url = format!("ws://{}/mqtt", self.ws);
                let (ws, _response) = tokio_tungstenite::client_async(url, tcp).await?;
                Ok(Link::Ws(Box::new(ws)))
            }
        }
    }

    /// A client whose CONNECT the broker has accepted, and the moment the
    /// client began to send that CONNECT: no Keep Alive period of the
    /// connection can have begun before it.
    async fn client(
        &self,
        listener: Listener,
        version: Version,
        hello: &Hello,
    ) -> Result<(Link, Instant), TestError> {
        let mut link = self.link(listener).await?;
        let sent = Instant::now();
        link.send(&version.connect(hello)).await?;
        let connack = link.next().await?.ok_or("closed instead of a CONNACK")?;
        // CONNACK with the code that accepts the connection in its fourth
        // byte: Reason Code 0x00 (5.0 §3.2.2.2), return code 0 (3.1.1
        // §3.2.2.3).
        assert_eq!(
            (connack.first(), connack.get(3)),
            (Some(&0x20), Some(&0x00)),
            "{connack:02x?}"
        );
        Ok((link, sent))
    }

    /// A 5.0 client on the TCP listener with Keep Alive 0, subscribed to
    /// `filter`.
    async fn subscriber(&self, client_id: &str, filter: &str) -> Result<Link, TestError> {
        let hello = Hello::new(client_id);
        let (mut link, _) = self.client(Listener::Tcp, Version::V5, &hello).await?;
        link.send(&Version::V5.subscribe(filter)).await?;
        link.expect("SUBACK", &Version::V5.suback()).await?;
        Ok(link)
    }
}

/// What the broker does first to end a connection whose Keep Alive has run
/// out must be `first`: a 5.0 client is sent DISCONNECT with Reason Code
/// 0x8D and then closed, a 3.1.1 client is closed and sent nothing.
async fn expect_keep_alive_timeout(
    link: &mut Link,
    version: Version,
    first: Option<&[u8]>,
) -> TestResult {
    match version {
        Version::V5 => {
            assert_eq!(first, Some(&KEEP_ALIVE_TIMEOUT[..]));
            link.expect_closed().await
        }
        Version::V311 => {
            assert_eq!(first, None);
            Ok(())
        }
    }
}

// ---- a client that sends nothing ----------------------------------------------------

/// A client connects with Keep Alive 1 and a Will and then sends nothing.
/// One and a half seconds after its CONNECT, not earlier, the broker ends
/// the connection as if the network had failed (5.0 `[MQTT-3.1.2-22]`,
/// 3.1.1 `[MQTT-3.1.2-24]`): a 5.0 client is sent DISCONNECT 0x8D, a 3.1.1
/// client nothing; the Will is published, once (5.0 §3.1.2.5, 3.1.1
/// §3.1.2.5); the socket is given up; the client identifier connects
/// again.
async fn silence_ends_the_connection(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> TestResult {
    let name = name_of(listener, version);
    let topic = format!("gone/{name}");
    let mut watcher = broker
        .subscriber(&format!("watcher-{name}"), &topic)
        .await?;
    let hello = Hello::new(&name)
        .keep_alive(KEEP_ALIVE)
        .will(&topic, b"lost");
    let (mut lamp, connected) = broker.client(listener, version, &hello).await?;

    // What the broker does next on the connection, and what its subscriber
    // is sent next, each with the time since the CONNECT was sent.
    let ending = async { (lamp.next().await, connected.elapsed()) };
    let publishing = async { (watcher.next().await, connected.elapsed()) };
    let ((end, ended), (will, published)) = tokio::join!(ending, publishing);
    assert!(ended >= PERIOD, "{name}: ended after {ended:?}");
    assert!(
        published >= PERIOD,
        "{name}: Will published after {published:?}"
    );
    let end = end?;
    expect_keep_alive_timeout(&mut lamp, version, end.as_deref()).await?;
    assert_eq!(will?, Some(Version::V5.publish(&topic, b"lost")), "{name}");
    lamp.expect_network_connection_closed().await?;

    // The Will was published once: nothing else is on its way to the
    // watcher. The client identifier connects again, and is served.
    watcher.expect_served().await?;
    let (mut again, _) = broker.client(listener, version, &Hello::new(&name)).await?;
    again.expect_served().await
}

#[tokio::test]
async fn a_client_that_sends_nothing_is_closed_after_one_and_a_half_times_its_keep_alive()
-> TestResult {
    let broker = listeners().await?;
    let clients = CLIENTS
        .iter()
        .map(|&(listener, version)| silence_ends_the_connection(&broker, listener, version));
    try_join_all(clients).await?;
    Ok(())
}

#[tokio::test]
async fn keep_alive_0_turns_the_mechanism_off() -> TestResult {
    let broker = listeners().await?;
    let mut clients = Vec::new();
    for (listener, version) in CLIENTS {
        let hello = Hello::new(&name_of(listener, version));
        let (client, _) = broker.client(listener, version, &hello).await?;
        clients.push(client);
    }
    // On the same listeners a client with Keep Alive 1 connects after them,
    // sends nothing either, and is closed.
    let hello = Hello::new("other").keep_alive(KEEP_ALIVE);
    let (mut other, _) = broker.client(Listener::Tcp, Version::V5, &hello).await?;
    other
        .expect("DISCONNECT with Reason Code 0x8D", &KEEP_ALIVE_TIMEOUT)
        .await?;
    other.expect_closed().await?;
    // The clients with Keep Alive 0 have been silent for longer by then,
    // and stay silent for twice that time more: "If Keep Alive is 0 the
    // Client is not obliged to send MQTT Control Packets on any particular
    // schedule" (5.0 §3.1.2.10).
    tokio::time::sleep(PERIOD * 2).await;
    for client in &mut clients {
        client.expect_served().await?;
    }
    Ok(())
}

// ---- a client that keeps sending ----------------------------------------------------

/// How long a client that is to stay connected goes on sending: longer than
/// one and a half times its Keep Alive.
const TALKING: Duration = Duration::from_secs(4);

/// The time such a client lets pass between the answer to one packet and
/// its next packet: a tenth of one and a half times its Keep Alive.
const PAUSE: Duration = Duration::from_millis(300);

/// How often a client tries to stay connected before the test gives up on
/// the machine it runs on ([`Outcome::HeldUp`]).
const ATTEMPTS: usize = 3;

/// A packet of a client and the type of the packet the broker answers it
/// with: the upper four bits of the first byte, the same in both versions
/// (5.0 §2.1.2, 3.1.1 §2.2.1).
struct Exchange {
    request: Vec<u8>,
    answer: u8,
}

/// PINGREQ, answered with PINGRESP (type 13).
fn pings(_version: Version, _name: &str) -> Vec<Exchange> {
    vec![Exchange {
        request: PINGREQ.to_vec(),
        answer: 13,
    }]
}

/// The packets of a client that has no need for PINGREQ, each with its
/// answer: SUBSCRIBE and SUBACK (type 9); PUBLISH at `QoS` 1 and PUBACK
/// (type 4); PUBLISH at `QoS` 2 and PUBREC (type 5); PUBREL, the client's
/// acknowledgement of that PUBREC (5.0 §3.6, 3.1.1 §3.6: flags 0010, the
/// packet identifier), and PUBCOMP (type 7); UNSUBSCRIBE and UNSUBACK (type
/// 11). Nobody is subscribed to the topic of the two PUBLISH.
fn packets_other_than_pingreq(version: Version, name: &str) -> Vec<Exchange> {
    let filter = format!("to/{name}");
    let topic = format!("from/{name}");
    let exchange = |request, answer| Exchange { request, answer };
    vec![
        exchange(version.subscribe(&filter), 9),
        exchange(version.publish_at(&topic, 1, 5), 4),
        exchange(version.publish_at(&topic, 2, 7), 5),
        exchange(vec![0x62, 0x02, 0x00, 0x07], 7),
        exchange(version.unsubscribe(&filter), 11),
    ]
}

/// How an attempt to stay connected ended, if it did not fail the test.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// The broker kept the connection for as long as packets arrived, and
    /// closed it when they stopped.
    Kept,
    /// The broker closed the connection while the client was sending, and
    /// had the right to: the last packet it had answered was sent one and a
    /// half times the Keep Alive before, or longer ago. The client was held
    /// up for that long, which says nothing about the broker.
    HeldUp,
}

/// A client connects with Keep Alive 2 and sends `exchanges`, one after the
/// other and over again, for four seconds: a packet 300 milliseconds after
/// the answer to the one before. One and a half times its Keep Alive is
/// three seconds, so the broker has to keep the connection, whichever
/// control packet it is that arrives (5.0 `[MQTT-3.1.2-22]`, "an MQTT
/// Control Packet"; 3.1.1 `[MQTT-3.1.2-24]`, "a Control Packet"). Then the
/// client stops, and the broker closes the connection three seconds after
/// the last packet, not earlier.
async fn stay_connected(
    broker: &Listeners,
    listener: Listener,
    version: Version,
    name: &str,
    exchanges: &[Exchange],
) -> Result<Outcome, TestError> {
    let hello = Hello::new(name).keep_alive(LONGER_KEEP_ALIVE);
    let (mut link, connected) = broker.client(listener, version, &hello).await?;
    // When the client began to send the last packet that the broker has
    // answered. The broker had that packet no earlier.
    let mut answered = connected;
    for exchange in exchanges.iter().cycle() {
        if connected.elapsed() >= TALKING {
            break;
        }
        tokio::time::sleep(PAUSE).await;
        let sent = Instant::now();
        let reply = match link.send(&exchange.request).await {
            Ok(()) => link.next().await?,
            // The broker has closed the connection.
            Err(_) => None,
        };
        let kind = reply
            .as_deref()
            .and_then(<[u8]>::first)
            .map(|first| first >> 4);
        if kind == Some(exchange.answer) {
            answered = sent;
            continue;
        }
        // No answer: the connection has been closed. Whether the broker
        // had the right to is for this client's own clock to say.
        let closed = reply.is_none()
            || (version == Version::V5 && reply.as_deref() == Some(&KEEP_ALIVE_TIMEOUT[..]));
        let silent = answered.elapsed();
        if !closed || silent < LONGER_PERIOD {
            return Err(format!(
                "{name}: {reply:02x?} instead of an answer of type {}, \
                 {silent:?} after the last packet with an answer was sent",
                exchange.answer
            )
            .into());
        }
        return Ok(Outcome::HeldUp);
    }

    // The client has sent packets for longer than one and a half times its
    // Keep Alive and is still connected. Now it sends nothing more.
    let end = link.next().await?;
    let silent = answered.elapsed();
    assert!(
        silent >= LONGER_PERIOD,
        "{name}: closed {silent:?} after its last packet was sent"
    );
    expect_keep_alive_timeout(&mut link, version, end.as_deref()).await?;
    Ok(Outcome::Kept)
}

/// [`stay_connected`], again if the client was held up.
async fn stays_connected_while_it_sends(
    broker: &Listeners,
    listener: Listener,
    version: Version,
    exchanges_of: fn(Version, &str) -> Vec<Exchange>,
) -> TestResult {
    for attempt in 1..=ATTEMPTS {
        let name = format!("{}-{attempt}", name_of(listener, version));
        let exchanges = exchanges_of(version, &name);
        let outcome = stay_connected(broker, listener, version, &name, &exchanges).await?;
        if outcome == Outcome::Kept {
            return Ok(());
        }
    }
    Err(format!(
        "{}: held up for {LONGER_PERIOD:?} or longer between two packets in each of \
         {ATTEMPTS} attempts",
        name_of(listener, version)
    )
    .into())
}

#[tokio::test]
async fn a_client_stays_connected_while_its_pingreq_keep_arriving() -> TestResult {
    let broker = listeners().await?;
    let clients = CLIENTS.iter().map(|&(listener, version)| {
        stays_connected_while_it_sends(&broker, listener, version, pings)
    });
    try_join_all(clients).await?;
    Ok(())
}

#[tokio::test]
async fn a_client_that_sends_no_pingreq_stays_connected_through_its_other_packets() -> TestResult {
    let broker = listeners().await?;
    let clients = CLIENTS.iter().map(|&(listener, version)| {
        stays_connected_while_it_sends(&broker, listener, version, packets_other_than_pingreq)
    });
    try_join_all(clients).await?;
    Ok(())
}

// ---- what is no whole packet --------------------------------------------------------

/// How many pieces a client sends at most, and the time between two of
/// them: 25 seconds of pieces for a connection that is to be closed after
/// one and a half.
const PIECES: usize = 100;
const PIECE_PAUSE: Duration = Duration::from_millis(250);

/// A client connects with Keep Alive 1 and a Will and then sends, every
/// quarter of a second, something that is no whole control packet: the
/// beginning of a PUBLISH and one more byte of it at a time, over WebSocket
/// also a Ping and a message without content ([`Link::send_piece`]). The
/// packet never gets whole. The rule counts control packets (5.0
/// `[MQTT-3.1.2-22]`, 3.1.1 `[MQTT-3.1.2-24]`), so the period that began
/// with the CONNECT runs out all the same: the Will is published while the
/// pieces are still arriving, and not before one and a half seconds.
async fn pieces_do_not_restart_the_period(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> TestResult {
    let name = name_of(listener, version);
    let topic = format!("gone/{name}");
    let mut watcher = broker
        .subscriber(&format!("watcher-{name}"), &topic)
        .await?;
    let hello = Hello::new(&name)
        .keep_alive(KEEP_ALIVE)
        .will(&topic, b"lost");
    let (mut lamp, connected) = broker.client(listener, version, &hello).await?;

    let pieces = async {
        for number in 0..PIECES {
            // A write may fail once the broker has closed the connection.
            let _ = lamp.send_piece(number).await;
            tokio::time::sleep(PIECE_PAUSE).await;
        }
    };
    let will = tokio::select! {
        will = watcher.next() => will?,
        () = pieces => {
            return Err(format!("{name}: still connected after {PIECES} pieces").into());
        }
    };
    let published = connected.elapsed();
    assert_eq!(will, Some(Version::V5.publish(&topic, b"lost")), "{name}");
    assert!(
        published >= PERIOD,
        "{name}: Will published after {published:?}"
    );
    Ok(())
}

#[tokio::test]
async fn what_is_no_whole_packet_does_not_restart_the_period() -> TestResult {
    let broker = listeners().await?;
    let clients = CLIENTS
        .iter()
        .map(|&(listener, version)| pieces_do_not_restart_the_period(&broker, listener, version));
    try_join_all(clients).await?;
    Ok(())
}

// ---- Keep Alive and session takeover ------------------------------------------------

/// The Keep Alive is that of a network connection. A connection with Keep
/// Alive 1 is taken over at once by one with Keep Alive 0: the first is
/// closed for the takeover (5.0 `[MQTT-3.1.4-3]`, DISCONNECT 0x8E; 3.1.1
/// `[MQTT-3.1.4-2]`), and the second, which sends nothing, is still served
/// when twice the period of the first has passed. A third connection, with
/// Keep Alive 1 again, takes over and sends nothing: it is closed for its
/// own Keep Alive, one and a half seconds after its CONNECT and not
/// earlier. Each Will is published once.
async fn the_keep_alive_is_that_of_the_connection(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> TestResult {
    let name = name_of(listener, version);
    let topic = format!("gone/{name}");
    let will = |message: &[u8]| Version::V5.publish(&topic, message);
    let mut watcher = broker
        .subscriber(&format!("watcher-{name}"), &topic)
        .await?;

    let hello = Hello::new(&name)
        .keep_alive(KEEP_ALIVE)
        .will(&topic, b"first");
    let (mut first, _) = broker.client(listener, version, &hello).await?;
    let hello = Hello::new(&name).will(&topic, b"second");
    let (mut second, _) = broker.client(listener, version, &hello).await?;
    if version == Version::V5 {
        first
            .expect("DISCONNECT with Reason Code 0x8E", &SESSION_TAKEN_OVER)
            .await?;
    }
    first.expect_closed().await?;
    watcher
        .expect("the Will of the first connection", &will(b"first"))
        .await?;

    // Twice the period of the first connection later nothing more has been
    // published, and the second connection is served: it has been sent
    // nothing, and its Keep Alive is 0.
    tokio::time::sleep(PERIOD * 2).await;
    watcher.expect_served().await?;
    second.expect_served().await?;

    let hello = Hello::new(&name)
        .keep_alive(KEEP_ALIVE)
        .will(&topic, b"third");
    let (mut third, connected) = broker.client(listener, version, &hello).await?;
    if version == Version::V5 {
        second
            .expect("DISCONNECT with Reason Code 0x8E", &SESSION_TAKEN_OVER)
            .await?;
    }
    second.expect_closed().await?;
    watcher
        .expect("the Will of the second connection", &will(b"second"))
        .await?;

    let end = third.next().await?;
    let silent = connected.elapsed();
    assert!(silent >= PERIOD, "{name}: ended after {silent:?}");
    expect_keep_alive_timeout(&mut third, version, end.as_deref()).await?;
    watcher
        .expect("the Will of the third connection", &will(b"third"))
        .await?;
    watcher.expect_served().await
}

#[tokio::test]
async fn the_keep_alive_of_a_connection_does_not_outlive_a_session_takeover() -> TestResult {
    let broker = listeners().await?;
    let clients = CLIENTS.iter().map(|&(listener, version)| {
        the_keep_alive_is_that_of_the_connection(&broker, listener, version)
    });
    try_join_all(clients).await?;
    Ok(())
}

//! What the listeners do with a network connection as such: which connection
//! a refused CONNECT closes, what becomes of a connection whose session is
//! taken over, and how large a packet a connection may announce. Every case
//! runs for MQTT 5.0 and MQTT 3.1.1 clients on the TCP, the TLS and the
//! WebSocket listener. Compiled only with `--features runtime`.
//!
//! At the end: what a 5.0 connection gets for a property that belongs to
//! another packet (5.0 §2.2.2.2), and what a connection of either version
//! gets for a packet with more properties or topic filters than the
//! listeners take in one packet; and how long a network connection may
//! take to deliver its CONNECT.
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019), "3.1.1" the
//! OASIS Standard "MQTT Version 3.1.1" (29 October 2014); section numbers and
//! `[MQTT-x.y.z-n]` statements name the one they are taken from. The 3.1.1
//! packets are written out in bytes from the packet layouts of that document,
//! the 5.0 packets go through the crate's v5 codec.
#![cfg(feature = "runtime")]

use bytes::Bytes;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::tls::acceptor_from_pem;
use cave_home_mqtt::runtime::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_PACKET_SIZE, DEFAULT_MAX_PROPERTIES,
    DEFAULT_MAX_TOPIC_FILTERS, Server,
};
use cave_home_mqtt::v5::codec::{decode_v5, encode_v5};
use cave_home_mqtt::v5::packet::{
    ConnectV5, PacketV5, PublishV5, RetainHandling, SubscribeV5, SubscriptionV5, Will,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use futures_util::{SinkExt, StreamExt};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step; a broker that stops answering fails the
/// test instead of hanging it.
const WAIT: Duration = Duration::from_secs(30);

/// PINGREQ and PINGRESP are the same two bytes in both versions (5.0 §3.12,
/// §3.13; 3.1.1 §3.12, §3.13).
const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];

const LISTENERS: [Listener; 3] = [Listener::Tcp, Listener::Tls, Listener::Ws];
const VERSIONS: [Version; 2] = [Version::V5, Version::V311];

// ---- packets ----------------------------------------------------------------------

/// A control packet: first header byte, the Remaining Length in the
/// variable-length encoding (5.0 §1.5.5, 3.1.1 §2.2.3), then the body.
fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = fixed_header(first, body.len());
    out.extend_from_slice(body);
    out
}

/// The fixed header alone: the first byte and a Remaining Length that
/// announces `remaining` bytes of body.
fn fixed_header(first: u8, remaining: usize) -> Vec<u8> {
    let mut out = vec![first];
    let mut left = remaining;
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
    out
}

/// A length-prefixed field (3.1.1 §1.5.3): a two-byte big-endian length,
/// then the bytes.
fn field(bytes: &[u8]) -> Vec<u8> {
    let mut out = u16::try_from(bytes.len())
        .unwrap_or(u16::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(bytes);
    out
}

/// What a client puts into its CONNECT.
#[derive(Clone, Debug)]
struct Hello {
    client_id: String,
    /// Will Topic and Will Message, published at `QoS` 0.
    will: Option<(String, Vec<u8>)>,
    /// User name and password.
    credentials: Option<(String, Vec<u8>)>,
}

impl Hello {
    fn new(client_id: &str) -> Self {
        Self {
            client_id: client_id.to_owned(),
            will: None,
            credentials: None,
        }
    }

    fn will(mut self, topic: &str, message: &[u8]) -> Self {
        self.will = Some((topic.to_owned(), message.to_vec()));
        self
    }

    fn credentials(mut self, user_name: &str, password: &[u8]) -> Self {
        self.credentials = Some((user_name.to_owned(), password.to_vec()));
        self
    }
}

/// The protocol version a client speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Version {
    V5,
    V311,
}

fn v5(packet: &PacketV5) -> Result<Vec<u8>, TestError> {
    Ok(encode_v5(packet)?.to_vec())
}

impl Version {
    /// CONNECT with a clean session and keep alive 0.
    fn connect(self, hello: &Hello) -> Result<Vec<u8>, TestError> {
        let (user_name, password) = hello.credentials.clone().unzip();
        match self {
            Self::V5 => v5(&PacketV5::Connect(ConnectV5 {
                client_id: hello.client_id.clone(),
                clean_start: true,
                keep_alive_secs: 0,
                properties: vec![],
                will: hello.will.clone().map(|(topic, message)| Will {
                    topic,
                    payload: Bytes::from(message),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    properties: vec![],
                }),
                username: user_name,
                password: password.map(Bytes::from),
            })),
            // 3.1.1 §3.1: protocol name, level 4, connect flags, keep alive;
            // then client identifier, Will Topic, Will Message, user name
            // and password, each present when its flag is set.
            Self::V311 => {
                let mut flags = 0x02;
                let mut payload = field(hello.client_id.as_bytes());
                if let Some((topic, message)) = &hello.will {
                    flags |= 0x04;
                    payload.extend(field(topic.as_bytes()));
                    payload.extend(field(message));
                }
                if let Some(user_name) = &user_name {
                    flags |= 0x80;
                    payload.extend(field(user_name.as_bytes()));
                }
                if let Some(password) = &password {
                    flags |= 0x40;
                    payload.extend(field(password));
                }
                let mut body = field(b"MQTT");
                body.extend_from_slice(&[0x04, flags, 0x00, 0x00]);
                body.extend(payload);
                Ok(packet(0x10, &body))
            }
        }
    }

    /// Whether `frame` is the CONNACK that accepts a connection: Reason Code
    /// 0x00 in 5.0 (§3.2.2.2), return code 0 in 3.1.1 (§3.2.2.3).
    fn accepts(self, frame: &[u8]) -> bool {
        match self {
            Self::V5 => matches!(
                decode_v5(frame),
                Ok((PacketV5::ConnAck(ack), _)) if ack.reason_code == ReasonCode::Success
            ),
            Self::V311 => frame == [0x20, 0x02, 0x00, 0x00],
        }
    }

    /// The CONNACK for a user name or password the broker refuses: 5.0
    /// Reason Code 0x86 without properties (§3.2.2.2), 3.1.1 return code 4
    /// (§3.2.2.3).
    fn refused_credentials(self) -> Vec<u8> {
        match self {
            Self::V5 => vec![0x20, 0x03, 0x00, 0x86, 0x00],
            Self::V311 => vec![0x20, 0x02, 0x00, 0x04],
        }
    }

    /// PUBLISH at `QoS` 0, as a client sends it and as a subscriber of the
    /// same version receives it.
    fn publish(self, topic: &str, payload: &[u8]) -> Result<Vec<u8>, TestError> {
        match self {
            Self::V5 => v5(&PacketV5::Publish(PublishV5 {
                topic: topic.to_owned(),
                qos: QoS::AtMostOnce,
                retain: false,
                dup: false,
                packet_id: None,
                properties: vec![],
                payload: Bytes::copy_from_slice(payload),
            })),
            // 3.1.1 §3.3: topic name, then the payload.
            Self::V311 => Ok(packet(
                0x30,
                &[&field(topic.as_bytes())[..], payload].concat(),
            )),
        }
    }

    /// SUBSCRIBE to one topic filter at `QoS` 0, packet identifier 1.
    fn subscribe(self, filter: &str) -> Result<Vec<u8>, TestError> {
        match self {
            Self::V5 => v5(&PacketV5::Subscribe(SubscribeV5 {
                packet_id: 1,
                properties: vec![],
                subscriptions: vec![SubscriptionV5 {
                    topic_filter: filter.to_owned(),
                    qos: QoS::AtMostOnce,
                    no_local: false,
                    retain_as_published: false,
                    retain_handling: RetainHandling::SendOnSubscribe,
                }],
            })),
            // 3.1.1 §3.8: packet identifier, topic filter, requested QoS.
            Self::V311 => Ok(packet(
                0x82,
                &[&[0x00, 0x01][..], &field(filter.as_bytes()), &[0x00]].concat(),
            )),
        }
    }

    /// The SUBACK that grants `QoS` 0 for packet identifier 1: 5.0 §3.9 with
    /// an empty property block, 3.1.1 §3.9.
    fn suback(self) -> Vec<u8> {
        match self {
            Self::V5 => vec![0x90, 0x04, 0x00, 0x01, 0x00, 0x00],
            Self::V311 => vec![0x90, 0x03, 0x00, 0x01, 0x00],
        }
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

/// A client's end of a connection to one of the listeners.
enum Link {
    Tcp(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    Ws(Box<WebSocketStream<TcpStream>>),
}

impl Link {
    /// Send bytes as they are; over WebSocket in one binary message.
    async fn send(&mut self, bytes: &[u8]) -> TestResult {
        match self {
            Self::Tcp(stream) => stream.write_all(bytes).await?,
            Self::Tls(stream) => {
                stream.write_all(bytes).await?;
                stream.flush().await?;
            }
            Self::Ws(ws) => ws.send(Message::Binary(bytes.to_vec())).await?,
        }
        Ok(())
    }

    /// The next packet from the broker as raw bytes, or `None` once it has
    /// closed the connection (over WebSocket: with a Close frame).
    async fn next(&mut self) -> Result<Option<Vec<u8>>, TestError> {
        match self {
            Self::Tcp(stream) => timeout(WAIT, read_frame(stream)).await?,
            Self::Tls(stream) => timeout(WAIT, read_frame(stream)).await?,
            Self::Ws(ws) => match timeout(WAIT, ws.next()).await? {
                Some(Ok(Message::Binary(bytes))) => Ok(Some(bytes)),
                Some(Ok(Message::Close(_))) => Ok(None),
                Some(Ok(other)) => Err(format!("unexpected message {other:?}").into()),
                Some(Err(error)) => Err(error.into()),
                None => Err("the WebSocket ended without a Close frame".into()),
            },
        }
    }

    /// The broker's next packet must be exactly `expected`.
    async fn expect(&mut self, expected: &[u8]) -> TestResult {
        let frame = self.next().await?;
        assert_eq!(frame.as_deref(), Some(expected));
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
        self.expect(&PINGRESP).await
    }

    /// The broker must give up the network connection altogether, not only
    /// stop sending on it: writing to it fails in the end.
    async fn expect_network_connection_closed(&mut self) -> TestResult {
        let probing = async {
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
        };
        timeout(WAIT, probing).await?;
        Ok(())
    }
}

/// A TCP, a TLS and a WebSocket listener on one broker.
struct Listeners {
    tcp: SocketAddr,
    tls: SocketAddr,
    ws: SocketAddr,
    connector: TlsConnector,
}

/// The three listeners of a server with the default settings.
async fn listeners(broker: Broker) -> Result<Listeners, TestError> {
    listeners_of(Server::new(broker)).await
}

async fn listeners_of(server: Server) -> Result<Listeners, TestError> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let acceptor = acceptor_from_pem(&cert.cert.pem(), &cert.key_pair.serialize_pem())?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert.cert.der().to_vec()))?;
    let config = ClientConfig::builder()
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
    let server = Arc::new(server);
    let (for_tls, for_ws) = (server.clone(), server.clone());
    tokio::spawn(async move {
        let _ = server.serve_tcp(tcp).await;
    });
    tokio::spawn(async move {
        let _ = for_tls.serve_tls(tls, acceptor).await;
    });
    tokio::spawn(async move {
        let _ = for_ws.serve_ws(ws).await;
    });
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

    /// A client whose CONNECT the broker has accepted.
    async fn client(
        &self,
        listener: Listener,
        version: Version,
        hello: &Hello,
    ) -> Result<Link, TestError> {
        let mut link = self.link(listener).await?;
        link.send(&version.connect(hello)?).await?;
        let connack = link.next().await?.ok_or("closed instead of a CONNACK")?;
        assert!(version.accepts(&connack), "{connack:02x?}");
        Ok(link)
    }

    /// A 5.0 client on the TCP listener, subscribed to `filter`.
    async fn watcher(&self, hello: &Hello, filter: &str) -> Result<Link, TestError> {
        let mut watcher = self.client(Listener::Tcp, Version::V5, hello).await?;
        watcher.send(&Version::V5.subscribe(filter)?).await?;
        watcher.expect(&Version::V5.suback()).await?;
        Ok(watcher)
    }
}

// ---- a refused CONNECT --------------------------------------------------------------

/// A broker that knows the user "anna" and refuses everybody else.
fn broker_for_anna() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_default_allow(true);
    auth.add_user("anna", b"secret");
    Broker::new(BrokerConfig::default(), auth)
}

fn anna(client_id: &str) -> Hello {
    Hello::new(client_id).credentials("anna", b"secret")
}

/// A second network connection sends a CONNECT for the client identifier of a
/// connected client, with a password the broker refuses. Only that second
/// connection is answered and closed (5.0 `[MQTT-3.2.2-7]`, 3.1.1
/// `[MQTT-3.2.2-5]`): takeover is for a CONNECT the broker accepts (5.0
/// `[MQTT-3.1.4-3]`, 3.1.1 `[MQTT-3.1.4-2]`).
async fn a_refused_connect_closes_only_its_own_connection(
    listener: Listener,
    version: Version,
) -> TestResult {
    let broker = listeners(broker_for_anna()).await?;
    let mut watcher = broker.watcher(&anna("watcher"), "gone/#").await?;
    let hello = anna("lamp").will("gone/lamp", b"lost");
    let mut lamp = broker.client(listener, version, &hello).await?;
    lamp.send(&version.subscribe("to/lamp")?).await?;
    lamp.expect(&version.suback()).await?;

    let refused = Hello::new("lamp").credentials("anna", b"wrong");
    let mut second = broker.link(listener).await?;
    second.send(&version.connect(&refused)?).await?;
    second.expect(&version.refused_credentials()).await?;
    second.expect_closed().await?;

    // The connected client is still served, with its session and its
    // subscription.
    lamp.expect_served().await?;
    watcher
        .send(&Version::V5.publish("to/lamp", b"on")?)
        .await?;
    lamp.expect(&version.publish("to/lamp", b"on")?).await?;
    // Its Will has not been published: the next message under gone/# is the
    // marker.
    let marker = Version::V5.publish("gone/marker", b"end")?;
    watcher.send(&marker).await?;
    watcher.expect(&marker).await?;
    lamp.expect_served().await
}

#[tokio::test]
async fn tcp_v5_a_refused_connect_closes_only_its_own_connection() -> TestResult {
    a_refused_connect_closes_only_its_own_connection(Listener::Tcp, Version::V5).await
}

#[tokio::test]
async fn tcp_v311_a_refused_connect_closes_only_its_own_connection() -> TestResult {
    a_refused_connect_closes_only_its_own_connection(Listener::Tcp, Version::V311).await
}

#[tokio::test]
async fn tls_v5_a_refused_connect_closes_only_its_own_connection() -> TestResult {
    a_refused_connect_closes_only_its_own_connection(Listener::Tls, Version::V5).await
}

#[tokio::test]
async fn tls_v311_a_refused_connect_closes_only_its_own_connection() -> TestResult {
    a_refused_connect_closes_only_its_own_connection(Listener::Tls, Version::V311).await
}

#[tokio::test]
async fn websocket_v5_a_refused_connect_closes_only_its_own_connection() -> TestResult {
    a_refused_connect_closes_only_its_own_connection(Listener::Ws, Version::V5).await
}

#[tokio::test]
async fn websocket_v311_a_refused_connect_closes_only_its_own_connection() -> TestResult {
    a_refused_connect_closes_only_its_own_connection(Listener::Ws, Version::V311).await
}

#[tokio::test]
async fn a_refused_connect_of_the_other_version_closes_only_its_own_connection() -> TestResult {
    // A 3.1.1 CONNECT for the identifier of a 5.0 client, and the reverse.
    for (connected, second_version) in [(Version::V5, Version::V311), (Version::V311, Version::V5)]
    {
        let broker = listeners(broker_for_anna()).await?;
        let mut lamp = broker
            .client(Listener::Tcp, connected, &anna("lamp"))
            .await?;
        let refused = Hello::new("lamp").credentials("anna", b"wrong");
        let mut second = broker.link(Listener::Tcp).await?;
        second.send(&second_version.connect(&refused)?).await?;
        second.expect(&second_version.refused_credentials()).await?;
        second.expect_closed().await?;
        lamp.expect_served().await?;
    }
    Ok(())
}

/// A CONNECT and the CONNACK it is answered with before the connection is
/// closed, if any.
type TurnedAway = (Vec<u8>, Option<Vec<u8>>);

/// CONNECT packets that are turned away before the broker is asked, each
/// naming the client identifier of a connected client where it can.
fn connects_turned_away_early(version: Version) -> Result<Vec<TurnedAway>, TestError> {
    // In both versions the fixed header of a short CONNECT is two bytes and
    // the protocol name six; then come protocol level and connect flags.
    const LEVEL: usize = 8;
    const FLAGS: usize = 9;
    // The reserved flag is set (5.0 [MQTT-3.1.2-3], 3.1.1 [MQTT-3.1.2-3]):
    // closed without a CONNACK (5.0 [MQTT-3.1.4-1], 3.1.1 [MQTT-3.1.4-1]).
    let mut reserved_flag = version.connect(&Hello::new("lamp"))?;
    reserved_flag[FLAGS] |= 0x01;
    // A protocol level the broker does not have is answered with return
    // code 0x01 in the 3.1.1 layout, then closed (3.1.1 [MQTT-3.1.2-2]).
    let mut level_3 = Version::V311.connect(&Hello::new("lamp"))?;
    level_3[LEVEL] = 0x03;
    let mut cases = vec![
        (reserved_flag, None),
        (level_3, Some(vec![0x20, 0x02, 0x00, 0x01])),
    ];
    if version == Version::V311 {
        // A zero-length client identifier with Clean Session 0 is refused
        // for its client identifier: return code 0x02, then closed (3.1.1
        // [MQTT-3.1.3-8]).
        let mut no_identifier = Version::V311.connect(&Hello::new(""))?;
        no_identifier[FLAGS] = 0x00;
        cases.push((no_identifier, Some(vec![0x20, 0x02, 0x00, 0x02])));
    }
    Ok(cases)
}

#[tokio::test]
async fn connects_turned_away_before_the_broker_is_asked_close_only_their_own_connection()
-> TestResult {
    for listener in LISTENERS {
        for version in VERSIONS {
            let broker = listeners(broker_for_anna()).await?;
            let mut watcher = broker.watcher(&anna("watcher"), "gone/#").await?;
            let hello = anna("lamp").will("gone/lamp", b"lost");
            let mut lamp = broker.client(listener, version, &hello).await?;
            for (connect, answer) in connects_turned_away_early(version)? {
                let mut second = broker.link(listener).await?;
                second.send(&connect).await?;
                if let Some(answer) = answer {
                    second.expect(&answer).await?;
                }
                second.expect_closed().await?;
                lamp.expect_served().await?;
            }
            let marker = Version::V5.publish("gone/marker", b"end")?;
            watcher.send(&marker).await?;
            watcher.expect(&marker).await?;
        }
    }
    Ok(())
}

// ---- session takeover ---------------------------------------------------------------

fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

/// The DISCONNECT a 5.0 client is sent before the broker closes its
/// connection: the Reason Code and an empty property block (5.0 §3.14).
fn disconnect(reason_code: u8) -> Vec<u8> {
    vec![0xe0, 0x02, reason_code, 0x00]
}

/// A second network connection sends a CONNECT the broker accepts for the
/// client identifier of a connected client. The existing client is
/// disconnected: a 5.0 client is sent DISCONNECT with Reason Code 0x8E
/// (Session taken over) and its network connection is closed (5.0
/// `[MQTT-3.1.4-3]`), a 3.1.1 client's network connection is closed (3.1.1
/// `[MQTT-3.1.4-2]`). From then on the old network connection is not read,
/// and its end does not disturb the new one.
async fn takeover_closes_the_old_network_connection(
    listener: Listener,
    old_version: Version,
    new_version: Version,
) -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut watcher = broker.watcher(&Hello::new("watcher"), "#").await?;
    let hello = Hello::new("lamp");
    let first = hello.clone().will("gone/lamp", b"first");
    let mut old = broker.client(listener, old_version, &first).await?;
    let second = hello.will("gone/lamp", b"second");
    let mut new = broker.client(listener, new_version, &second).await?;

    // What the old connection sends from now on does not reach the broker.
    // (The write itself may already fail: the connection is being closed.)
    let late = old_version.publish("from/old", b"late")?;
    let _ = old.send(&late).await;
    if old_version == Version::V5 {
        old.expect(&disconnect(0x8e)).await?;
    }
    old.expect_closed().await?;
    old.expect_network_connection_closed().await?;

    // The new connection is served and has been sent nothing on behalf of
    // the old one. Up to the marker the watcher has seen neither the late
    // PUBLISH nor the Will of the new connection. (Whether the Will of the
    // old connection is published at this point is not what this test is
    // about; it is let through.)
    new.expect_served().await?;
    let marker = Version::V5.publish("from/marker", b"end")?;
    watcher.send(&marker).await?;
    loop {
        let frame = watcher.next().await?.ok_or("the watcher was closed")?;
        if frame == marker {
            break;
        }
        assert_eq!(frame, Version::V5.publish("gone/lamp", b"first")?);
    }

    // The new connection is the registered one: it gets what it subscribes
    // to, and its own end publishes its Will, once.
    new.send(&new_version.subscribe("to/lamp")?).await?;
    new.expect(&new_version.suback()).await?;
    let message = Version::V5.publish("to/lamp", b"on")?;
    watcher.send(&message).await?;
    watcher.expect(&message).await?;
    new.expect(&new_version.publish("to/lamp", b"on")?).await?;
    drop(new);
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"second")?)
        .await?;
    watcher.expect_served().await
}

#[tokio::test]
async fn tcp_v5_takeover_closes_the_old_network_connection() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Tcp, Version::V5, Version::V5).await
}

#[tokio::test]
async fn tcp_v311_takeover_closes_the_old_network_connection() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Tcp, Version::V311, Version::V311).await
}

#[tokio::test]
async fn tls_v5_takeover_closes_the_old_network_connection() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Tls, Version::V5, Version::V5).await
}

#[tokio::test]
async fn tls_v311_takeover_closes_the_old_network_connection() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Tls, Version::V311, Version::V311).await
}

#[tokio::test]
async fn websocket_v5_takeover_closes_the_old_network_connection() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Ws, Version::V5, Version::V5).await
}

#[tokio::test]
async fn websocket_v311_takeover_closes_the_old_network_connection() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Ws, Version::V311, Version::V311).await
}

#[tokio::test]
async fn takeover_by_a_v311_client_closes_the_network_connection_of_a_v5_client() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Tcp, Version::V5, Version::V311).await
}

#[tokio::test]
async fn takeover_by_a_v5_client_closes_the_network_connection_of_a_v311_client() -> TestResult {
    takeover_closes_the_old_network_connection(Listener::Tcp, Version::V311, Version::V5).await
}

// ---- the Will of a connection that is taken over ------------------------------------

/// The existing client of a session that is taken over has a Will Message,
/// and the takeover ends its session (Clean Start 1, Clean Session 1). The
/// Will is published: 5.0 `[MQTT-3.1.4-3]`, "If the existing Client has a
/// Will Message, that Will Message is published as described in section
/// 3.1.2.5."; 3.1.1 `[MQTT-3.1.2-8]`, "The Will Message MUST be published
/// when the Network Connection is subsequently closed unless the Will
/// Message has been deleted by the Server on receipt of a DISCONNECT
/// Packet". It is published once, to its subscribers and not to the new
/// connection. When the old network connection has ended, neither that Will
/// has been published again nor the Will of the new connection, which is
/// published when the new connection ends.
async fn takeover_publishes_the_will_of_the_old_network_connection(
    listener: Listener,
    old_version: Version,
    new_version: Version,
) -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut watcher = broker.watcher(&Hello::new("watcher"), "#").await?;
    let hello = Hello::new("lamp");
    let first = hello.clone().will("gone/lamp", b"first");
    let mut old = broker.client(listener, old_version, &first).await?;
    let second = hello.will("gone/lamp", b"second");
    let mut new = broker.client(listener, new_version, &second).await?;

    // The Will of the old connection is the next packet for the watcher.
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"first")?)
        .await?;

    // The old connection is closed and its socket given up: its end has
    // reached the broker.
    if old_version == Version::V5 {
        old.expect(&disconnect(0x8e)).await?;
    }
    old.expect_closed().await?;
    old.expect_network_connection_closed().await?;

    // The new connection has been sent its CONNACK and nothing else. Up to
    // the marker the watcher has been sent nothing either: no second copy
    // of the old Will, and not the Will of the new connection.
    new.expect_served().await?;
    let marker = Version::V5.publish("from/marker", b"end")?;
    watcher.send(&marker).await?;
    watcher.expect(&marker).await?;

    // The Will of the new connection is published at its own end, once.
    drop(new);
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"second")?)
        .await?;
    watcher.expect_served().await
}

#[tokio::test]
async fn tcp_v5_takeover_publishes_the_will_of_the_old_network_connection() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Tcp,
        Version::V5,
        Version::V5,
    )
    .await
}

#[tokio::test]
async fn tcp_v311_takeover_publishes_the_will_of_the_old_network_connection() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Tcp,
        Version::V311,
        Version::V311,
    )
    .await
}

#[tokio::test]
async fn tls_v5_takeover_publishes_the_will_of_the_old_network_connection() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Tls,
        Version::V5,
        Version::V5,
    )
    .await
}

#[tokio::test]
async fn tls_v311_takeover_publishes_the_will_of_the_old_network_connection() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Tls,
        Version::V311,
        Version::V311,
    )
    .await
}

#[tokio::test]
async fn websocket_v5_takeover_publishes_the_will_of_the_old_network_connection() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Ws,
        Version::V5,
        Version::V5,
    )
    .await
}

#[tokio::test]
async fn websocket_v311_takeover_publishes_the_will_of_the_old_network_connection() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Ws,
        Version::V311,
        Version::V311,
    )
    .await
}

#[tokio::test]
async fn takeover_by_a_v311_client_publishes_the_will_of_a_v5_client() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Tcp,
        Version::V5,
        Version::V311,
    )
    .await
}

#[tokio::test]
async fn takeover_by_a_v5_client_publishes_the_will_of_a_v311_client() -> TestResult {
    takeover_publishes_the_will_of_the_old_network_connection(
        Listener::Tcp,
        Version::V311,
        Version::V5,
    )
    .await
}

/// CONNECT of the 5.0 client "lamp" for a session that outlives its network
/// connection by five minutes and is not started afresh (Clean Start 0,
/// Session Expiry Interval 300; 5.0 §3.1.2.11.2), with the Will `message`
/// on "gone/lamp" and `will_properties`.
fn lamp_with_a_session(
    message: &'static [u8],
    will_properties: Vec<Property>,
) -> Result<Vec<u8>, TestError> {
    v5(&PacketV5::Connect(ConnectV5 {
        client_id: "lamp".to_owned(),
        clean_start: false,
        keep_alive_secs: 0,
        properties: vec![Property::SessionExpiryInterval(300)],
        will: Some(Will {
            topic: "gone/lamp".to_owned(),
            payload: Bytes::from_static(message),
            qos: QoS::AtMostOnce,
            retain: false,
            properties: will_properties,
        }),
        username: None,
        password: None,
    }))
}

/// A 5.0 client on the TCP listener whose CONNECT `connect` the broker has
/// accepted, and the Session Present flag of its CONNACK (5.0 §3.2.2.1.1).
async fn accepted(broker: &Listeners, connect: &[u8]) -> Result<(Link, bool), TestError> {
    let mut link = broker.link(Listener::Tcp).await?;
    link.send(connect).await?;
    let connack = link.next().await?.ok_or("closed instead of a CONNACK")?;
    match decode_v5(&connack)? {
        (PacketV5::ConnAck(ack), _) if ack.reason_code == ReasonCode::Success => {
            Ok((link, ack.session_present))
        }
        (other, _) => Err(format!("expected a CONNACK that accepts, got {other:?}").into()),
    }
}

#[tokio::test]
async fn tcp_v5_a_session_subscribed_to_the_will_of_its_old_connection_gets_it_after_the_connack()
-> TestResult {
    let broker = listeners(open_broker()).await?;
    let (mut old, session_present) =
        accepted(&broker, &lamp_with_a_session(b"first", vec![])?).await?;
    assert!(!session_present);
    old.send(&Version::V5.subscribe("gone/#")?).await?;
    old.expect(&Version::V5.suback()).await?;

    // The session continues on the new connection, with its subscription.
    // 5.0 [MQTT-3.2.0-1]: "The Server MUST send a CONNACK with a 0x00
    // (Success) Reason Code before sending any Packet other than AUTH". The
    // Will of the old connection (no Will Delay Interval: published because
    // the network connection is closed, 5.0 §3.1.4) follows the CONNACK.
    let (mut new, session_present) =
        accepted(&broker, &lamp_with_a_session(b"second", vec![])?).await?;
    assert!(session_present);
    new.expect(&Version::V5.publish("gone/lamp", b"first")?)
        .await?;
    old.expect(&disconnect(0x8e)).await?;
    old.expect_closed().await?;
    old.expect_network_connection_closed().await?;
    // Once, and nothing of the Will of the new connection.
    new.expect_served().await
}

#[tokio::test]
async fn tcp_v5_a_delayed_will_is_not_published_when_its_session_continues() -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut watcher = broker.watcher(&Hello::new("watcher"), "#").await?;
    let delayed = lamp_with_a_session(b"first", vec![Property::WillDelayInterval(30)])?;
    let (mut old, _) = accepted(&broker, &delayed).await?;

    // 5.0 [MQTT-3.1.3-9]: "If a new Network Connection to this Session is
    // made before the Will Delay Interval has passed, the Server MUST NOT
    // send the Will Message."
    let (mut new, session_present) =
        accepted(&broker, &lamp_with_a_session(b"second", vec![])?).await?;
    assert!(session_present);
    old.expect(&disconnect(0x8e)).await?;
    old.expect_closed().await?;
    old.expect_network_connection_closed().await?;
    new.expect_served().await?;
    let marker = Version::V5.publish("from/marker", b"end")?;
    watcher.send(&marker).await?;
    watcher.expect(&marker).await?;

    // The Will of the new connection, which has no delay, is published at
    // the end of that connection.
    drop(new);
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"second")?)
        .await?;
    watcher.expect_served().await
}

/// CONNECT of the 5.0 client "lamp" that is not started afresh and has no
/// Session Expiry Interval (Clean Start 0; 5.0 §3.1.2.11.2: "If it is set to
/// 0, or is absent, the Session ends when the Network Connection is
/// closed."), with the Will `message` on "gone/lamp".
fn lamp_without_session_expiry(message: &'static [u8]) -> Result<Vec<u8>, TestError> {
    v5(&PacketV5::Connect(ConnectV5 {
        client_id: "lamp".to_owned(),
        clean_start: false,
        keep_alive_secs: 0,
        properties: vec![],
        will: Some(Will {
            topic: "gone/lamp".to_owned(),
            payload: Bytes::from_static(message),
            qos: QoS::AtMostOnce,
            retain: false,
            properties: vec![],
        }),
        username: None,
        password: None,
    }))
}

#[tokio::test]
async fn tcp_v5_a_takeover_ends_a_session_without_session_expiry() -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut watcher = broker.watcher(&Hello::new("watcher"), "#").await?;
    let (mut old, session_present) =
        accepted(&broker, &lamp_without_session_expiry(b"first")?).await?;
    assert!(!session_present);
    old.send(&Version::V5.subscribe("to/lamp")?).await?;
    old.expect(&Version::V5.suback()).await?;

    // 5.0 §3.1.4, non-normative: with Session Expiry Interval 0 on the
    // existing network connection "the original Session is ended on the
    // takeover". The new CONNECT has Clean Start 0 and finds no Session
    // State: Session Present 0 (5.0 [MQTT-3.2.2-3]).
    let (mut new, session_present) =
        accepted(&broker, &lamp_without_session_expiry(b"second")?).await?;
    assert!(!session_present);
    old.expect(&disconnect(0x8e)).await?;
    old.expect_closed().await?;
    old.expect_network_connection_closed().await?;
    // The Will of the old connection is published.
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"first")?)
        .await?;

    // The subscription of the old session is gone: a message for its topic
    // filter reaches the watcher and not the new connection.
    let message = Version::V5.publish("to/lamp", b"on")?;
    watcher.send(&message).await?;
    watcher.expect(&message).await?;
    new.expect_served().await?;

    // The new connection has a session of its own: it gets what it
    // subscribes to, and its Will is published at its own end. Each Will
    // was published once.
    new.send(&Version::V5.subscribe("to/lamp")?).await?;
    new.expect(&Version::V5.suback()).await?;
    watcher.send(&message).await?;
    watcher.expect(&message).await?;
    new.expect(&message).await?;
    drop(new);
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"second")?)
        .await?;
    watcher.expect_served().await
}

// ---- maximum packet size ------------------------------------------------------------

/// The largest packet a server reads unless it is configured otherwise, in
/// bytes from the first header byte to the last byte of the body (5.0
/// §3.2.2.3.6 with §2.1.4): 8 MiB.
const MAX_PACKET_SIZE: usize = 8 * 1024 * 1024;

/// The fixed header of a packet of `size` bytes in all. Every size used here
/// takes a Remaining Length of four bytes.
fn announce(first: u8, size: usize) -> Vec<u8> {
    fixed_header(first, size - 5)
}

/// Before CONNECT a connection announces a packet above the maximum packet
/// size and sends nothing of its body. The body is not waited for: the
/// connection is closed without a reply.
async fn a_packet_above_the_maximum_before_connect_closes_the_connection(
    listener: Listener,
) -> TestResult {
    let broker = listeners(open_broker()).await?;
    let openers = [
        // One byte more than the maximum, as a CONNECT and as a PUBLISH.
        announce(0x10, MAX_PACKET_SIZE + 1),
        announce(0x30, MAX_PACKET_SIZE + 1),
        // The largest Remaining Length there is: 268 435 455.
        vec![0x30, 0xff, 0xff, 0xff, 0x7f],
    ];
    for opener in openers {
        let mut link = broker.link(listener).await?;
        link.send(&opener).await?;
        assert_eq!(link.next().await?, None, "{opener:02x?}");
    }
    // The listener goes on serving.
    broker
        .client(listener, Version::V5, &Hello::new("after"))
        .await?
        .expect_served()
        .await
}

#[tokio::test]
async fn tcp_a_packet_above_the_maximum_before_connect_closes_the_connection() -> TestResult {
    a_packet_above_the_maximum_before_connect_closes_the_connection(Listener::Tcp).await
}

#[tokio::test]
async fn tls_a_packet_above_the_maximum_before_connect_closes_the_connection() -> TestResult {
    a_packet_above_the_maximum_before_connect_closes_the_connection(Listener::Tls).await
}

#[tokio::test]
async fn websocket_a_packet_above_the_maximum_before_connect_closes_the_connection() -> TestResult {
    a_packet_above_the_maximum_before_connect_closes_the_connection(Listener::Ws).await
}

/// A connected client announces a packet above the maximum packet size and
/// sends nothing of its body. The body is not waited for: a 5.0 client is
/// sent DISCONNECT with Reason Code 0x95 (Packet too large) and its
/// connection is closed (5.0 §3.2.2.3.6, `[MQTT-4.13.1-1]`); a 3.1.1
/// client's connection is closed (3.1.1 `[MQTT-4.8.0-1]`). The client did
/// not disconnect, so its Will is published (§3.1.2.5 in both).
async fn a_packet_above_the_maximum_ends_the_connection_of_a_client(
    listener: Listener,
    version: Version,
) -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut watcher = broker.watcher(&Hello::new("watcher"), "gone/#").await?;
    let hello = Hello::new("lamp").will("gone/lamp", b"lost");
    let mut lamp = broker.client(listener, version, &hello).await?;
    lamp.send(&announce(0x30, MAX_PACKET_SIZE + 1)).await?;
    if version == Version::V5 {
        lamp.expect(&disconnect(0x95)).await?;
    }
    lamp.expect_closed().await?;
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"lost")?)
        .await
}

#[tokio::test]
async fn tcp_v5_a_packet_above_the_maximum_ends_the_connection_of_a_client() -> TestResult {
    a_packet_above_the_maximum_ends_the_connection_of_a_client(Listener::Tcp, Version::V5).await
}

#[tokio::test]
async fn tcp_v311_a_packet_above_the_maximum_ends_the_connection_of_a_client() -> TestResult {
    a_packet_above_the_maximum_ends_the_connection_of_a_client(Listener::Tcp, Version::V311).await
}

#[tokio::test]
async fn tls_v5_a_packet_above_the_maximum_ends_the_connection_of_a_client() -> TestResult {
    a_packet_above_the_maximum_ends_the_connection_of_a_client(Listener::Tls, Version::V5).await
}

#[tokio::test]
async fn tls_v311_a_packet_above_the_maximum_ends_the_connection_of_a_client() -> TestResult {
    a_packet_above_the_maximum_ends_the_connection_of_a_client(Listener::Tls, Version::V311).await
}

#[tokio::test]
async fn websocket_v5_a_packet_above_the_maximum_ends_the_connection_of_a_client() -> TestResult {
    a_packet_above_the_maximum_ends_the_connection_of_a_client(Listener::Ws, Version::V5).await
}

#[tokio::test]
async fn websocket_v311_a_packet_above_the_maximum_ends_the_connection_of_a_client() -> TestResult {
    a_packet_above_the_maximum_ends_the_connection_of_a_client(Listener::Ws, Version::V311).await
}

#[tokio::test]
async fn connack_announces_the_maximum_packet_size_to_v5_clients() -> TestResult {
    // 5.0 §3.2.2.3.6: a server that will not process packets above a size
    // says so in the CONNACK property Maximum Packet Size (0x27), a Four
    // Byte Integer: 0x0080_0000 is 8 MiB. Behind it is Receive Maximum (0x21,
    // §3.2.2.3.3), 1000. 3.1.1 has no properties; its
    // CONNACK stays flags and return code (3.1.1 §3.2).
    let broker = listeners(open_broker()).await?;
    for listener in LISTENERS {
        let mut modern = broker.link(listener).await?;
        modern
            .send(&Version::V5.connect(&Hello::new("modern"))?)
            .await?;
        modern
            .expect(&[
                0x20, 0x0b, 0x00, 0x00, 0x08, 0x27, 0x00, 0x80, 0x00, 0x00, 0x21, 0x03, 0xe8,
            ])
            .await?;
        let mut legacy = broker.link(listener).await?;
        legacy
            .send(&Version::V311.connect(&Hello::new("legacy"))?)
            .await?;
        legacy.expect(&[0x20, 0x02, 0x00, 0x00]).await?;
    }
    Ok(())
}

#[tokio::test]
async fn websocket_frame_announced_above_the_maximum_closes_the_connection() -> TestResult {
    // The WebSocket layer underneath has frames and lengths of its own (RFC
    // 6455 §5.2): a frame header that announces a payload above the maximum
    // packet size is not waited for either.
    let broker = listeners(open_broker()).await?;
    let mut stream = TcpStream::connect(broker.ws).await?;
    let upgrade = format!(
        "GET /mqtt HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        broker.ws
    );
    stream.write_all(upgrade.as_bytes()).await?;
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        response.push(timeout(WAIT, stream.read_u8()).await??);
    }
    assert!(response.starts_with(b"HTTP/1.1 101"), "{response:02x?}");

    // A final binary frame, masked, with a 64-bit payload length of one
    // byte more than the maximum; then the masking key and no payload.
    let mut header = vec![0x82, 0xff];
    header.extend_from_slice(&u64::try_from(MAX_PACKET_SIZE + 1)?.to_be_bytes());
    header.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    stream.write_all(&header).await?;
    // Whatever the WebSocket layer says last, the connection ends.
    let mut rest = Vec::new();
    let _ = timeout(WAIT, stream.read_to_end(&mut rest)).await?;
    Ok(())
}

#[test]
fn the_maximum_packet_size_is_8_mib_unless_set() -> TestResult {
    assert_eq!(usize::try_from(DEFAULT_MAX_PACKET_SIZE)?, MAX_PACKET_SIZE);
    let server = Server::new(open_broker());
    assert_eq!(server.max_packet_size(), DEFAULT_MAX_PACKET_SIZE);
    assert_eq!(server.with_max_packet_size(1024).max_packet_size(), 1024);
    // 0 is not a size the CONNACK property can carry (5.0 §3.2.2.3.6); the
    // smallest one is taken instead.
    let server = Server::new(open_broker()).with_max_packet_size(0);
    assert_eq!(server.max_packet_size(), 1);
    Ok(())
}

/// A server whose maximum packet size is set to 1024 bytes tells 5.0 clients
/// so, serves a packet of exactly 1024 bytes, and does not wait for the body
/// of one that is announced with 1025.
async fn a_set_maximum_packet_size_is_announced_and_enforced(
    listener: Listener,
    version: Version,
) -> TestResult {
    let server = Server::new(open_broker()).with_max_packet_size(1024);
    let broker = listeners_of(server).await?;
    let mut link = broker.link(listener).await?;
    link.send(&version.connect(&Hello::new("lamp"))?).await?;
    let connack: &[u8] = match version {
        // Maximum Packet Size (0x27) 0x0000_0400, Receive Maximum (0x21) 1000.
        Version::V5 => &[
            0x20, 0x0b, 0x00, 0x00, 0x08, 0x27, 0x00, 0x00, 0x04, 0x00, 0x21, 0x03, 0xe8,
        ],
        Version::V311 => &[0x20, 0x02, 0x00, 0x00],
    };
    link.expect(connack).await?;
    link.send(&version.subscribe("t")?).await?;
    link.expect(&version.suback()).await?;

    // Fixed header 3 bytes, topic name 3, in 5.0 one byte of property
    // length; the payload fills the packet up to 1024 bytes.
    let payload = match version {
        Version::V5 => vec![0x5a; 1017],
        Version::V311 => vec![0x5a; 1018],
    };
    let largest = version.publish("t", &payload)?;
    assert_eq!(largest.len(), 1024);
    link.send(&largest).await?;
    link.expect(&largest).await?;

    link.send(&fixed_header(0x30, 1025 - 3)).await?;
    if version == Version::V5 {
        link.expect(&disconnect(0x95)).await?;
    }
    link.expect_closed().await
}

#[tokio::test]
async fn a_set_maximum_packet_size_is_announced_and_enforced_on_every_listener() -> TestResult {
    for listener in LISTENERS {
        for version in VERSIONS {
            a_set_maximum_packet_size_is_announced_and_enforced(listener, version).await?;
        }
    }
    Ok(())
}

// ---- a property of another packet ---------------------------------------------------

/// A property block (5.0 §2.2.2): the Property Length, a Variable Byte
/// Integer like the Remaining Length, then the properties.
fn property_block(properties: &[u8]) -> Vec<u8> {
    let mut out = fixed_header(0x00, properties.len()).split_off(1);
    out.extend_from_slice(properties);
    out
}

/// A 5.0 CONNECT of the client "lamp" with Clean Start and keep alive 0,
/// written out from 5.0 §3.1 around the property block `properties`.
fn v5_connect_with(properties: &[u8]) -> Vec<u8> {
    let mut body = field(b"MQTT");
    body.extend_from_slice(&[0x05, 0x02, 0x00, 0x00]);
    body.extend_from_slice(properties);
    body.extend(field(b"lamp"));
    packet(0x10, &body)
}

/// A 5.0 PUBLISH at `QoS` 0 with the payload "on", written out from 5.0
/// §3.3 around the property block `properties`.
fn v5_publish_with(topic: &str, properties: &[u8]) -> Vec<u8> {
    packet(
        0x30,
        &[&field(topic.as_bytes())[..], properties, b"on"].concat(),
    )
}

/// A CONNECT whose property block holds a Subscription Identifier (0x0B),
/// which Table 2-4 lists for PUBLISH and SUBSCRIBE only, is a Malformed
/// Packet (5.0 §2.2.2.2) and the connection is closed (5.0
/// `[MQTT-3.1.4-1]`). The listeners close a CONNECT they cannot decode
/// without a CONNACK; §4.13.1 allows one with Reason Code 0x81 before the
/// close ("MAY").
async fn a_connect_with_a_property_of_another_packet_is_closed(listener: Listener) -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut link = broker.link(listener).await?;
    link.send(&v5_connect_with(&property_block(&[0x0b, 0x01])))
        .await?;
    link.expect_closed().await?;

    // The same CONNECT around a property of its own, Receive Maximum (0x21)
    // 10, is accepted.
    let mut link = broker.link(listener).await?;
    link.send(&v5_connect_with(&property_block(&[0x21, 0x00, 0x0a])))
        .await?;
    let connack = link.next().await?.ok_or("closed instead of a CONNACK")?;
    assert!(Version::V5.accepts(&connack), "{connack:02x?}");
    link.expect_served().await
}

#[tokio::test]
async fn tcp_a_connect_with_a_property_of_another_packet_is_closed() -> TestResult {
    a_connect_with_a_property_of_another_packet_is_closed(Listener::Tcp).await
}

#[tokio::test]
async fn tls_a_connect_with_a_property_of_another_packet_is_closed() -> TestResult {
    a_connect_with_a_property_of_another_packet_is_closed(Listener::Tls).await
}

#[tokio::test]
async fn websocket_a_connect_with_a_property_of_another_packet_is_closed() -> TestResult {
    a_connect_with_a_property_of_another_packet_is_closed(Listener::Ws).await
}

/// A connected 5.0 client sends a PUBLISH whose property block holds a
/// Receive Maximum (0x21), which Table 2-4 lists for CONNECT and CONNACK
/// only: a Malformed Packet (5.0 §2.2.2.2). The message is not delivered,
/// the connection is closed (5.0 `[MQTT-4.13.1-1]`), and the Will is
/// published, because the client did not disconnect (5.0 §3.1.2.5). The
/// listeners close the connection of a packet they cannot decode without a
/// DISCONNECT; §4.13.1 says the server "SHOULD" send one with Reason Code
/// 0x81 first.
async fn a_publish_with_a_property_of_another_packet_ends_the_connection(
    listener: Listener,
) -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut watcher = broker.watcher(&Hello::new("watcher"), "#").await?;
    let hello = Hello::new("lamp").will("gone/lamp", b"lost");
    let mut lamp = broker.client(listener, Version::V5, &hello).await?;

    // A PUBLISH around a property of its own, Payload Format Indicator
    // (0x01) 1, is delivered with it (5.0 `[MQTT-3.3.2-4]`).
    let own = v5_publish_with("from/lamp", &property_block(&[0x01, 0x01]));
    lamp.send(&own).await?;
    watcher.expect(&own).await?;

    // The next thing the watcher sees after the refused PUBLISH is the Will.
    lamp.send(&v5_publish_with(
        "from/lamp",
        &property_block(&[0x21, 0x00, 0x0a]),
    ))
    .await?;
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"lost")?)
        .await?;
    lamp.expect_closed().await
}

#[tokio::test]
async fn tcp_a_publish_with_a_property_of_another_packet_ends_the_connection() -> TestResult {
    a_publish_with_a_property_of_another_packet_ends_the_connection(Listener::Tcp).await
}

#[tokio::test]
async fn tls_a_publish_with_a_property_of_another_packet_ends_the_connection() -> TestResult {
    a_publish_with_a_property_of_another_packet_ends_the_connection(Listener::Tls).await
}

#[tokio::test]
async fn websocket_a_publish_with_a_property_of_another_packet_ends_the_connection() -> TestResult {
    a_publish_with_a_property_of_another_packet_ends_the_connection(Listener::Ws).await
}

// ---- more than one packet may repeat ------------------------------------------------
//
// The listeners take at most 256 properties in one property block and at
// most 1024 topic filters in one SUBSCRIBE or UNSUBSCRIBE unless they are
// configured otherwise. The standards set no such limits, so a packet above
// one is not malformed: it exceeds a limit of this implementation. A 5.0
// client is told so with Reason Code 0x97 (Quota exceeded: "An implementation
// or administrative imposed limit has been exceeded", 5.0 §3.2.2.2 and
// §3.14.2.1) - in a CONNACK for a CONNECT, in a DISCONNECT for a later
// packet - and the connection is closed (5.0 `[MQTT-4.13.2-1]`). 3.1.1 has
// no packet for this; the connection of a 3.1.1 client is closed (3.1.1
// §4.8).

/// A User Property with an empty name and an empty value (5.0 §1.5.7).
const USER_PROPERTY: &[u8] = &[0x26, 0x00, 0x00, 0x00, 0x00];

/// A SUBSCRIBE with packet identifier 1 that names the topic filter "t"
/// `filters` times, each time for `QoS` 0: 5.0 §3.8 with an empty property
/// block, 3.1.1 §3.8.
fn subscribe_to(version: Version, filters: usize) -> Vec<u8> {
    let mut body = vec![0x00, 0x01];
    if version == Version::V5 {
        body.push(0x00);
    }
    for _ in 0..filters {
        body.extend(field(b"t"));
        body.push(0x00);
    }
    packet(0x82, &body)
}

/// The SUBACK that grants `QoS` 0 `filters` times for packet identifier 1:
/// 5.0 §3.9 with an empty property block, 3.1.1 §3.9.
fn suback_for(version: Version, filters: usize) -> Vec<u8> {
    let mut body = vec![0x00, 0x01];
    if version == Version::V5 {
        body.push(0x00);
    }
    body.resize(body.len() + filters, 0x00);
    packet(0x90, &body)
}

/// An UNSUBSCRIBE with packet identifier 1 that names the topic filter "t"
/// `filters` times: 5.0 §3.10 with an empty property block, 3.1.1 §3.10.
fn unsubscribe_from(version: Version, filters: usize) -> Vec<u8> {
    let mut body = vec![0x00, 0x01];
    if version == Version::V5 {
        body.push(0x00);
    }
    for _ in 0..filters {
        body.extend(field(b"t"));
    }
    packet(0xa2, &body)
}

/// A watcher of the Wills under gone/#, and the client "lamp" on `listener`
/// with a Will there.
async fn watcher_and_lamp(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> Result<(Link, Link), TestError> {
    let watcher = broker.watcher(&Hello::new("watcher"), "gone/#").await?;
    let hello = Hello::new("lamp").will("gone/lamp", b"lost");
    let lamp = broker.client(listener, version, &hello).await?;
    Ok((watcher, lamp))
}

/// The connection of "lamp" ends for a packet above a limit: a 5.0 client is
/// sent DISCONNECT with Reason Code 0x97 first. The client did not
/// disconnect, so its Will is published.
async fn expect_ended_over_a_limit(
    version: Version,
    lamp: &mut Link,
    watcher: &mut Link,
) -> TestResult {
    if version == Version::V5 {
        lamp.expect(&disconnect(0x97)).await?;
    }
    lamp.expect_closed().await?;
    watcher
        .expect(&Version::V5.publish("gone/lamp", b"lost")?)
        .await
}

#[tokio::test]
async fn a_v5_connect_with_more_than_256_properties_is_refused_with_quota_exceeded() -> TestResult {
    for listener in LISTENERS {
        let broker = listeners(open_broker()).await?;
        // 256 properties are within the limit.
        let mut lamp = broker.link(listener).await?;
        let within = property_block(&USER_PROPERTY.repeat(256));
        lamp.send(&v5_connect_with(&within)).await?;
        let connack = lamp.next().await?.ok_or("closed instead of a CONNACK")?;
        assert!(Version::V5.accepts(&connack), "{connack:02x?}");

        // 257: CONNACK with Reason Code 0x97 and no properties, then closed
        // (5.0 `[MQTT-3.2.2-7]`). The CONNECT names the client identifier of
        // the connected client, which is not disturbed.
        let mut second = broker.link(listener).await?;
        let above = property_block(&USER_PROPERTY.repeat(257));
        second.send(&v5_connect_with(&above)).await?;
        second.expect(&[0x20, 0x03, 0x00, 0x97, 0x00]).await?;
        second.expect_closed().await?;
        lamp.expect_served().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_v5_publish_with_more_than_256_properties_ends_the_connection() -> TestResult {
    for listener in LISTENERS {
        let broker = listeners(open_broker()).await?;
        let mut watcher = broker.watcher(&Hello::new("watcher"), "#").await?;
        let hello = Hello::new("lamp").will("gone/lamp", b"lost");
        let mut lamp = broker.client(listener, Version::V5, &hello).await?;

        // With 256 User Properties the message is delivered, and they with
        // it (5.0 `[MQTT-3.3.2-17]`).
        let within = v5_publish_with("from/lamp", &property_block(&USER_PROPERTY.repeat(256)));
        lamp.send(&within).await?;
        watcher.expect(&within).await?;

        // With 257 it is not: the next thing the watcher sees is the Will.
        let above = v5_publish_with("from/lamp", &property_block(&USER_PROPERTY.repeat(257)));
        lamp.send(&above).await?;
        watcher
            .expect(&Version::V5.publish("gone/lamp", b"lost")?)
            .await?;
        lamp.expect(&disconnect(0x97)).await?;
        lamp.expect_closed().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_v5_subscribe_with_more_than_256_properties_ends_the_connection() -> TestResult {
    for listener in LISTENERS {
        let broker = listeners(open_broker()).await?;
        let (mut watcher, mut lamp) = watcher_and_lamp(&broker, listener, Version::V5).await?;
        // 5.0 §3.8: packet identifier 1, the property block, the topic
        // filter "t" with Subscription Options 0.
        let subscribe = |properties: usize| {
            let block = property_block(&USER_PROPERTY.repeat(properties));
            let body = [&[0x00, 0x01][..], &block, &field(b"t"), &[0x00]].concat();
            packet(0x82, &body)
        };
        lamp.send(&subscribe(256)).await?;
        lamp.expect(&Version::V5.suback()).await?;
        lamp.send(&subscribe(257)).await?;
        expect_ended_over_a_limit(Version::V5, &mut lamp, &mut watcher).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_subscribe_of_more_than_1024_topic_filters_ends_the_connection() -> TestResult {
    for listener in LISTENERS {
        for version in VERSIONS {
            let broker = listeners(open_broker()).await?;
            let (mut watcher, mut lamp) = watcher_and_lamp(&broker, listener, version).await?;
            lamp.send(&subscribe_to(version, 1024)).await?;
            lamp.expect(&suback_for(version, 1024)).await?;
            lamp.send(&subscribe_to(version, 1025)).await?;
            expect_ended_over_a_limit(version, &mut lamp, &mut watcher).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_unsubscribe_of_more_than_1024_topic_filters_ends_the_connection() -> TestResult {
    for listener in LISTENERS {
        for version in VERSIONS {
            let broker = listeners(open_broker()).await?;
            let (mut watcher, mut lamp) = watcher_and_lamp(&broker, listener, version).await?;
            lamp.send(&unsubscribe_from(version, 1024)).await?;
            let unsuback = lamp.next().await?.ok_or("closed instead of an UNSUBACK")?;
            // 5.0 §3.11: packet identifier, an empty property block and a
            // Reason Code for each topic filter; 3.1.1 §3.11: the packet
            // identifier.
            match version {
                Version::V5 => {
                    assert_eq!(unsuback[..6], [0xb0, 0x83, 0x08, 0x00, 0x01, 0x00]);
                    assert_eq!(unsuback.len(), 3 + 3 + 1024);
                }
                Version::V311 => assert_eq!(unsuback, [0xb0, 0x02, 0x00, 0x01]),
            }
            lamp.send(&unsubscribe_from(version, 1025)).await?;
            expect_ended_over_a_limit(version, &mut lamp, &mut watcher).await?;
        }
    }
    Ok(())
}

#[test]
fn the_limits_on_one_packet_are_256_properties_and_1024_topic_filters_unless_set() {
    assert_eq!(DEFAULT_MAX_PROPERTIES, 256);
    assert_eq!(DEFAULT_MAX_TOPIC_FILTERS, 1024);
    let server = Server::new(open_broker());
    assert_eq!(server.max_properties(), DEFAULT_MAX_PROPERTIES);
    assert_eq!(server.max_topic_filters(), DEFAULT_MAX_TOPIC_FILTERS);
    let server = server.with_max_properties(8).with_max_topic_filters(2000);
    assert_eq!(
        (server.max_properties(), server.max_topic_filters()),
        (8, 2000)
    );
    assert_eq!(server.max_packet_size(), DEFAULT_MAX_PACKET_SIZE);
    // 0 is taken as 1, as for the maximum packet size.
    let server = Server::new(open_broker())
        .with_max_properties(0)
        .with_max_topic_filters(0);
    assert_eq!(
        (server.max_properties(), server.max_topic_filters()),
        (1, 1)
    );
}

/// A server set to 2 properties in one property block and 3 topic filters in
/// one packet serves packets at these limits and ends the connection for a
/// packet with one more.
async fn set_limits_on_one_packet_are_enforced(listener: Listener, version: Version) -> TestResult {
    let server = Server::new(open_broker())
        .with_max_properties(2)
        .with_max_topic_filters(3);
    let broker = listeners_of(server).await?;
    let (mut watcher, mut lamp) = watcher_and_lamp(&broker, listener, version).await?;
    lamp.send(&subscribe_to(version, 3)).await?;
    lamp.expect(&suback_for(version, 3)).await?;
    lamp.send(&unsubscribe_from(version, 3)).await?;
    let unsuback = lamp.next().await?.ok_or("closed instead of an UNSUBACK")?;
    assert_eq!(unsuback.first(), Some(&0xb0));
    lamp.send(&subscribe_to(version, 4)).await?;
    expect_ended_over_a_limit(version, &mut lamp, &mut watcher).await?;

    let hello = Hello::new("lamp").will("gone/lamp", b"lost");
    let mut lamp = broker.client(listener, version, &hello).await?;
    lamp.send(&unsubscribe_from(version, 4)).await?;
    expect_ended_over_a_limit(version, &mut lamp, &mut watcher).await?;

    if version == Version::V5 {
        let block = |properties: usize| property_block(&USER_PROPERTY.repeat(properties));
        let mut lamp = broker.link(listener).await?;
        lamp.send(&v5_connect_with(&block(2))).await?;
        let connack = lamp.next().await?.ok_or("closed instead of a CONNACK")?;
        assert!(version.accepts(&connack), "{connack:02x?}");
        let mut second = broker.link(listener).await?;
        second.send(&v5_connect_with(&block(3))).await?;
        second.expect(&[0x20, 0x03, 0x00, 0x97, 0x00]).await?;
        second.expect_closed().await?;

        let mut all = broker.watcher(&Hello::new("all"), "from/#").await?;
        let within = v5_publish_with("from/lamp", &block(2));
        lamp.send(&within).await?;
        all.expect(&within).await?;
        lamp.send(&v5_publish_with("from/lamp", &block(3))).await?;
        lamp.expect(&disconnect(0x97)).await?;
        lamp.expect_closed().await?;
    }
    Ok(())
}

#[tokio::test]
async fn set_limits_on_one_packet_are_enforced_on_every_listener() -> TestResult {
    for listener in LISTENERS {
        for version in VERSIONS {
            set_limits_on_one_packet_are_enforced(listener, version).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn limits_set_above_the_default_ones_are_honoured() -> TestResult {
    let server = Server::new(open_broker())
        .with_max_properties(300)
        .with_max_topic_filters(2000);
    let broker = listeners_of(server).await?;
    for version in VERSIONS {
        let hello = Hello::new("lamp");
        let mut lamp = broker.client(Listener::Tcp, version, &hello).await?;
        lamp.send(&subscribe_to(version, 1025)).await?;
        lamp.expect(&suback_for(version, 1025)).await?;
    }
    let mut lamp = broker.link(Listener::Tcp).await?;
    let block = property_block(&USER_PROPERTY.repeat(257));
    lamp.send(&v5_connect_with(&block)).await?;
    let connack = lamp.next().await?.ok_or("closed instead of a CONNACK")?;
    assert!(Version::V5.accepts(&connack), "{connack:02x?}");
    lamp.expect_served().await
}

// ---- the wait for CONNECT -----------------------------------------------------------
//
// 5.0 §3.1.4 and 3.1.1 §3.1.4, step 1 in both: "If the Server does not
// receive a CONNECT packet within a reasonable amount of time after the
// Network Connection is established, the Server SHOULD close the Network
// Connection." Unless configured otherwise the listeners wait 10 seconds,
// counted from the moment they accept the network connection until a whole
// CONNECT has been read; the TLS handshake and the WebSocket upgrade are
// part of that time, and bytes that arrive do not extend it. Then the
// connection is closed without a packet.
//
// Every wait below has an upper bound, `WAIT` (30 seconds): a connection
// that is to be closed after 10 seconds and is still open after 30 fails
// its test.

/// The wait for CONNECT of a server that has not been given another one.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// A network connection to `listener` on which the client side has not
/// started TLS or WebSocket: bare TCP.
async fn bare_tcp(listener: SocketAddr) -> Result<Link, TestError> {
    Ok(Link::Tcp(TcpStream::connect(listener).await?))
}

/// What the broker sends next on a connection that has not been accepted:
/// a packet, or `None` when it ends the connection instead. How the end
/// shows on this side - the end of the stream, a Close frame, a reset
/// after a write that came too late - is not looked at.
async fn answer_or_end(link: &mut Link) -> Result<Option<Vec<u8>>, TestError> {
    let answer = async {
        match link {
            Link::Tcp(stream) => read_frame(stream).await.ok().flatten(),
            Link::Tls(stream) => read_frame(stream).await.ok().flatten(),
            Link::Ws(ws) => match ws.next().await {
                Some(Ok(Message::Binary(bytes))) => Some(bytes),
                _ => None,
            },
        }
    };
    Ok(timeout(WAIT, answer).await?)
}

#[tokio::test]
async fn a_connection_that_sends_no_connect_is_closed() -> TestResult {
    let broker = listeners(open_broker()).await?;
    // The network connection is established - on the TLS listener the
    // handshake is done, on the WebSocket listener the upgrade - and then
    // nothing is sent.
    let mut tcp = broker.link(Listener::Tcp).await?;
    let mut tls = broker.link(Listener::Tls).await?;
    let mut ws = broker.link(Listener::Ws).await?;
    let ends = tokio::try_join!(
        answer_or_end(&mut tcp),
        answer_or_end(&mut tls),
        answer_or_end(&mut ws),
    )?;
    assert_eq!(ends, (None, None, None));
    // The listeners go on serving.
    for listener in LISTENERS {
        broker
            .client(listener, Version::V5, &Hello::new("after"))
            .await?
            .expect_served()
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_connection_that_does_not_get_as_far_as_mqtt_is_closed() -> TestResult {
    let broker = listeners(open_broker()).await?;
    // TCP connections to the TLS listener: one sends nothing, one the
    // header of a TLS handshake record (RFC 8446 §5.1) and nothing of the
    // record itself.
    let mut silent_tls = bare_tcp(broker.tls).await?;
    let mut started_tls = bare_tcp(broker.tls).await?;
    started_tls.send(&[0x16, 0x03, 0x01, 0x00, 0xc8]).await?;
    // TCP connections to the WebSocket listener: one sends nothing, one
    // the request line of the upgrade and no header after it.
    let mut silent_ws = bare_tcp(broker.ws).await?;
    let mut started_ws = bare_tcp(broker.ws).await?;
    started_ws.send(b"GET /mqtt HTTP/1.1\r\n").await?;
    let ends = tokio::try_join!(
        answer_or_end(&mut silent_tls),
        answer_or_end(&mut started_tls),
        answer_or_end(&mut silent_ws),
        answer_or_end(&mut started_ws),
    )?;
    assert_eq!(ends, (None, None, None, None));
    Ok(())
}

/// A CONNECT is sent in pieces: one byte at once, then all but its last byte
/// after `pause`, then the last byte after `pause` again. Returns what the
/// broker answers, `None` when it has closed the connection.
async fn connect_slowly(
    broker: &Listeners,
    listener: Listener,
    version: Version,
    pause: Duration,
) -> Result<Option<Vec<u8>>, TestError> {
    let connect = version.connect(&Hello::new("slow"))?;
    let (last, rest) = connect.split_last().ok_or("an empty CONNECT")?;
    let mut link = broker.link(listener).await?;
    link.send(&rest[..1]).await?;
    tokio::time::sleep(pause).await;
    // From here on the broker may have closed the connection already.
    let _ = link.send(&rest[1..]).await;
    tokio::time::sleep(pause).await;
    let _ = link.send(&[*last]).await;
    answer_or_end(&mut link).await
}

#[tokio::test]
async fn a_connect_that_is_not_complete_in_time_is_not_served() -> TestResult {
    let broker = listeners(open_broker()).await?;
    // Bytes arrive at the start, after 6 and after 12 seconds: never more
    // than 10 seconds apart, and the CONNECT is whole 2 seconds after the
    // wait has ended. The time is counted from the start, not from the last
    // byte: no CONNACK, the connection is closed.
    let pause = CONNECT_WAIT * 3 / 5;
    let mut attempts = Vec::new();
    for listener in LISTENERS {
        for version in VERSIONS {
            attempts.push(connect_slowly(&broker, listener, version, pause));
        }
    }
    for answer in futures_util::future::try_join_all(attempts).await? {
        assert_eq!(answer, None);
    }
    Ok(())
}

#[tokio::test]
async fn a_client_that_connects_at_once_is_served_long_after_the_wait_for_connect() -> TestResult {
    let broker = listeners(open_broker()).await?;
    let mut clients = Vec::new();
    for listener in LISTENERS {
        for version in VERSIONS {
            let hello = Hello::new(&format!("{listener:?}-{version:?}"));
            clients.push(broker.client(listener, version, &hello).await?);
        }
    }
    // Once the CONNECT has been read the wait is over; a client that then
    // sends nothing stays connected. (Keep Alive is 0 in these CONNECTs.)
    tokio::time::sleep(CONNECT_WAIT + CONNECT_WAIT / 4).await;
    for client in &mut clients {
        client.expect_served().await?;
    }
    Ok(())
}

#[test]
fn the_wait_for_connect_is_10_seconds_unless_set() {
    assert_eq!(DEFAULT_CONNECT_TIMEOUT, CONNECT_WAIT);
    let server = Server::new(open_broker());
    assert_eq!(server.connect_timeout(), DEFAULT_CONNECT_TIMEOUT);
    let server = server.with_connect_timeout(Duration::from_millis(250));
    assert_eq!(server.connect_timeout(), Duration::from_millis(250));
    // The other limits are not touched by it.
    assert_eq!(server.max_packet_size(), DEFAULT_MAX_PACKET_SIZE);
    assert_eq!(server.max_properties(), DEFAULT_MAX_PROPERTIES);
    assert_eq!(server.max_topic_filters(), DEFAULT_MAX_TOPIC_FILTERS);
}

/// The listeners of a server that waits `wait` for a CONNECT.
async fn listeners_waiting(wait: Duration) -> Result<Listeners, TestError> {
    listeners_of(Server::new(open_broker()).with_connect_timeout(wait)).await
}

#[tokio::test]
async fn a_set_wait_for_connect_ends_the_connections_without_a_connect() -> TestResult {
    // Three seconds instead of ten. That the connections are closed is waited
    // for with the same upper bound as before.
    let broker = listeners_waiting(Duration::from_secs(3)).await?;
    let mut tcp = broker.link(Listener::Tcp).await?;
    let mut tls = broker.link(Listener::Tls).await?;
    let mut ws = broker.link(Listener::Ws).await?;
    let mut silent_tls = bare_tcp(broker.tls).await?;
    let mut started_tls = bare_tcp(broker.tls).await?;
    started_tls.send(&[0x16, 0x03, 0x01, 0x00, 0xc8]).await?;
    let mut silent_ws = bare_tcp(broker.ws).await?;
    let mut started_ws = bare_tcp(broker.ws).await?;
    started_ws.send(b"GET /mqtt HTTP/1.1\r\n").await?;
    let ends = tokio::try_join!(
        answer_or_end(&mut tcp),
        answer_or_end(&mut tls),
        answer_or_end(&mut ws),
        answer_or_end(&mut silent_tls),
        answer_or_end(&mut started_tls),
        answer_or_end(&mut silent_ws),
        answer_or_end(&mut started_ws),
    )?;
    assert_eq!(ends, (None, None, None, None, None, None, None));
    for listener in LISTENERS {
        for version in VERSIONS {
            broker
                .client(listener, version, &Hello::new("after"))
                .await?
                .expect_served()
                .await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_set_wait_for_connect_is_counted_from_the_start_of_the_connection() -> TestResult {
    // A wait of 3 seconds; bytes arrive at the start, after 2.5 and after 5
    // seconds: never more than 3 seconds apart, and the CONNECT is whole 2
    // seconds after the wait has ended.
    let broker = listeners_waiting(Duration::from_secs(3)).await?;
    let pause = Duration::from_millis(2500);
    let mut attempts = Vec::new();
    for listener in LISTENERS {
        for version in VERSIONS {
            attempts.push(connect_slowly(&broker, listener, version, pause));
        }
    }
    for answer in futures_util::future::try_join_all(attempts).await? {
        assert_eq!(answer, None);
    }
    Ok(())
}

#[tokio::test]
async fn a_set_wait_for_connect_ends_with_the_connect() -> TestResult {
    // A wait of 3 seconds. Clients that connect at once are served, and
    // still are when twice that time has passed without a byte from them.
    let wait = Duration::from_secs(3);
    let broker = listeners_waiting(wait).await?;
    let mut clients = Vec::new();
    for listener in LISTENERS {
        for version in VERSIONS {
            let hello = Hello::new(&format!("{listener:?}-{version:?}"));
            clients.push(broker.client(listener, version, &hello).await?);
        }
    }
    tokio::time::sleep(wait * 2).await;
    for client in &mut clients {
        client.expect_served().await?;
    }
    Ok(())
}

//! What waits at the listeners for a client, and how long closing takes.
//! Compiled only with `--features runtime`.
//!
//! Everything the broker addresses to a client waits for the writer of the
//! client's network connection: PUBLISH packets it subscribed to, and the
//! answers to its own packets. A client that does not read, or reads more
//! slowly than packets arrive for it, lets that grow. The listeners hold a
//! limited amount for one connection. The packet that does not fit is not
//! queued and the connection is closed, without a DISCONNECT: the client is
//! not reading, and 5.0 leaves the packet optional (`[MQTT-4.13.2-1]`: the
//! connection is closed "whether or not the CONNACK or DISCONNECT is
//! sent"; 5.0 §4.13.2 names "a shortage of memory" among the errors a
//! receiver may meet, 3.1.1 §4.8 has the server close the connection). The
//! broker hears of it as of every connection that ends without a DISCONNECT
//! from the client, so the Will is published (5.0 §3.1.2.5: "The Server
//! closes the Network Connection without first receiving a DISCONNECT
//! packet with a Reason Code 0x00"; 3.1.1 `[MQTT-3.1.2-8]`). Other clients
//! are not held up: they get every message, in the order it was published
//! (5.0 `[MQTT-4.6.0-5]`, 3.1.1 `[MQTT-4.6.0-6]`).
//!
//! A connection that is to be closed, for whatever reason, is given up
//! after a limited time even when its writer cannot write, and its client
//! identifier can connect again.
//!
//! What a client sends can wait at the listeners too: a WebSocket message
//! may hold any number of packets (5.0 `[MQTT-6.0.0-2]`, 3.1.1
//! `[MQTT-6.0.0-2]`). The listeners take them one at a time, as from a
//! byte stream: a packet is served before the next one is looked at, the
//! packets in front of one that is not taken have been served, and the
//! answers to them count against the same limit as everything else that
//! waits for the client.
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019), "3.1.1"
//! the OASIS Standard "MQTT Version 3.1.1" (29 October 2014). The packets
//! are written out in bytes from the packet layouts of those documents.
#![cfg(feature = "runtime")]

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::tls::acceptor_from_pem;
use cave_home_mqtt::runtime::{
    DEFAULT_CLOSE_TIMEOUT, DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_PACKET_SIZE,
    DEFAULT_MAX_PROPERTIES, DEFAULT_MAX_QUEUED_BYTES, DEFAULT_MAX_TOPIC_FILTERS, Server,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::BTreeSet;
use std::future::Future;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::{Instant, timeout};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step; a broker that stops answering, or does
/// not close a connection it is to close, fails the test instead of hanging
/// it.
const WAIT: Duration = Duration::from_secs(60);

/// PINGREQ and PINGRESP are the same two bytes in both versions (5.0 §3.12,
/// §3.13; 3.1.1 §3.12, §3.13).
const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];

const MIB: usize = 1024 * 1024;

/// What waits for one connection at most unless the server is given
/// another limit: 16 MiB.
const QUEUED_AT_MOST: usize = 16 * MIB;

/// The size the tests of answers that are not read ask for two socket
/// buffers of every connection: the send buffer on the broker's side and
/// the receive buffer on the client's. 4 KiB.
///
/// What a broker writes for a client that does not read is held by the
/// system first, in those two buffers, and waits at the listeners only when
/// they are full. How much the system holds is its own matter. On a
/// loopback interface it is megabytes, and megabytes are millions of
/// PINGRESP, each of them a packet for the listeners to serve first. With
/// buffers of a few kilobytes the writer of a connection cannot write any
/// more after a few kilobytes of them, whatever the machine.
const SMALL_SOCKET_BUFFER: u32 = 4096;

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

    /// CONNECT with Clean Start (a clean session) and Keep Alive 0 (5.0
    /// §3.1, 3.1.1 §3.1). `will` is the Will Topic and the Will Payload,
    /// published at `QoS` 0.
    fn connect(self, client_id: &str, will: Option<(&str, &[u8])>) -> Vec<u8> {
        let level = match self {
            Self::V5 => 0x05,
            Self::V311 => 0x04,
        };
        let mut flags = 0x02;
        let mut payload = field(client_id.as_bytes());
        if let Some((topic, message)) = will {
            flags |= 0x04;
            // 5.0 §3.1.3.2: the Will Properties come first.
            payload.extend_from_slice(self.no_properties());
            payload.extend(field(topic.as_bytes()));
            payload.extend(field(message));
        }
        let mut body = field(b"MQTT");
        body.extend_from_slice(&[level, flags, 0x00, 0x00]);
        body.extend_from_slice(self.no_properties());
        body.extend(payload);
        packet(0x10, &body)
    }

    /// PUBLISH at `QoS` 0 (5.0 §3.3, 3.1.1 §3.3), as a client sends it and
    /// as a subscriber of the same version receives it.
    fn publish(self, topic: &str, payload: &[u8], retain: bool) -> Vec<u8> {
        let mut body = field(topic.as_bytes());
        body.extend_from_slice(self.no_properties());
        body.extend_from_slice(payload);
        packet(if retain { 0x31 } else { 0x30 }, &body)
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
}

/// The Will Topic and the Will Payload of the client `client_id`.
fn will_of(client_id: &str) -> (String, &'static [u8]) {
    (format!("gone/{client_id}"), b"lost")
}

/// The Will of the client `client_id` as a 5.0 subscriber receives it.
fn will_message(client_id: &str) -> Vec<u8> {
    let (topic, message) = will_of(client_id);
    Version::V5.publish(&topic, message, false)
}

/// The 5.0 PUBLISH number `number` on the topic "data": 1 MiB of payload
/// that begins with the number.
fn large_message(number: usize) -> Vec<u8> {
    let mut payload = vec![0x5a; MIB];
    let digits = format!("{number:08}");
    payload[..digits.len()].copy_from_slice(digits.as_bytes());
    Version::V5.publish("data", &payload, false)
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

    /// The broker's next packet must be exactly `expected`. `what` names it
    /// in the failure, which does not print the packets: they can be large.
    async fn expect(&mut self, what: &str, expected: &[u8]) -> TestResult {
        let frame = self.next().await?;
        assert!(
            frame.as_deref() == Some(expected),
            "{what}: the broker sent {} bytes that are not it",
            frame.map_or(0, |frame| frame.len())
        );
        Ok(())
    }

    /// PINGREQ must be answered next: the connection is served, and nothing
    /// else was on its way to this client.
    async fn expect_served(&mut self) -> TestResult {
        self.send(&PINGREQ).await?;
        self.expect("PINGRESP", &PINGRESP).await
    }

    /// SUBSCRIBE to `filter` and wait for the SUBACK.
    async fn subscribe(&mut self, version: Version, filter: &str) -> TestResult {
        self.send(&version.subscribe(filter)).await?;
        self.expect("SUBACK", &version.suback()).await
    }

    /// Read what the broker still sends until the connection is over, and
    /// return how many bytes of MQTT packets that was. How the end shows on
    /// this side — the end of the stream, a Close frame, a reset, a TLS
    /// stream that is cut short — is not looked at.
    async fn rest(&mut self) -> Result<usize, TestError> {
        within("the end of the connection", async {
            let mut received = 0;
            let mut chunk = vec![0_u8; 64 * 1024];
            loop {
                let read = match self {
                    Self::Tcp(stream) => stream.read(&mut chunk).await.unwrap_or(0),
                    Self::Tls(stream) => stream.read(&mut chunk).await.unwrap_or(0),
                    Self::Ws(ws) => match ws.next().await {
                        Some(Ok(Message::Binary(bytes))) => bytes.len(),
                        _ => 0,
                    },
                };
                if read == 0 {
                    return received;
                }
                received += read;
            }
        })
        .await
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
                    // Whatever the WebSocket layer makes of it: only the
                    // socket underneath tells.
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
    /// The size the socket of every client is asked for as its receive
    /// buffer; `None` leaves the size to the system.
    receive_buffer: Option<u32>,
}

/// A broker that anyone may use.
fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

/// The three listeners of a server with the default settings.
async fn listeners() -> Result<Listeners, TestError> {
    listeners_of(Server::new(open_broker())).await
}

/// The three listeners of a server with the default settings, with
/// [`SMALL_SOCKET_BUFFER`] for the send buffer of every socket of the
/// broker and for the receive buffer of every socket of a client.
async fn listeners_with_small_socket_buffers() -> Result<Listeners, TestError> {
    listeners_with(Server::new(open_broker()), Some(SMALL_SOCKET_BUFFER)).await
}

/// A listener on a free port of the loopback interface. With `send_buffer`
/// the sockets of its connections are asked for a send buffer of that
/// size: a connection gets the buffer sizes of the listener that accepts
/// it.
async fn listener(send_buffer: Option<u32>) -> Result<TcpListener, TestError> {
    let Some(size) = send_buffer else {
        return Ok(TcpListener::bind("127.0.0.1:0").await?);
    };
    let socket = TcpSocket::new_v4()?;
    socket.set_send_buffer_size(size)?;
    socket.bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    Ok(socket.listen(1024)?)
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

/// The three listeners of `server`, with socket buffers of the sizes the
/// system gives them.
async fn listeners_of(server: Server) -> Result<Listeners, TestError> {
    listeners_with(server, None).await
}

/// The three listeners of `server`. They run on a thread and a runtime of
/// their own: whatever keeps the listeners busy, a wait of a test ends when
/// its time is up. With `socket_buffer`, that is the size the sockets of
/// the broker are asked for as their send buffer and the sockets of the
/// clients as their receive buffer.
async fn listeners_with(
    server: Server,
    socket_buffer: Option<u32>,
) -> Result<Listeners, TestError> {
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

    let tcp = listener(socket_buffer).await?;
    let tls = listener(socket_buffer).await?;
    let ws = listener(socket_buffer).await?;
    let listeners = Listeners {
        tcp: tcp.local_addr()?,
        tls: tls.local_addr()?,
        ws: ws.local_addr()?,
        connector: TlsConnector::from(Arc::new(config)),
        receive_buffer: socket_buffer,
    };
    let (tcp, tls, ws) = (tcp.into_std()?, tls.into_std()?, ws.into_std()?);
    std::thread::spawn(move || serve(&server, tcp, tls, ws, acceptor));
    Ok(listeners)
}

impl Listeners {
    /// A TCP connection to `address`. Its socket is asked for the receive
    /// buffer the clients of these listeners have, if they have one.
    async fn connect(&self, address: SocketAddr) -> Result<TcpStream, TestError> {
        let Some(size) = self.receive_buffer else {
            return Ok(TcpStream::connect(address).await?);
        };
        let socket = TcpSocket::new_v4()?;
        socket.set_recv_buffer_size(size)?;
        Ok(socket.connect(address).await?)
    }

    /// A new network connection, before CONNECT.
    async fn link(&self, listener: Listener) -> Result<Link, TestError> {
        match listener {
            Listener::Tcp => Ok(Link::Tcp(self.connect(self.tcp).await?)),
            Listener::Tls => {
                let tcp = self.connect(self.tls).await?;
                let name = ServerName::try_from("localhost")?;
                let tls = self.connector.connect(name, tcp).await?;
                Ok(Link::Tls(Box::new(tls)))
            }
            Listener::Ws => {
                let tcp = self.connect(self.ws).await?;
                let url = format!("ws://{}/mqtt", self.ws);
                let (ws, _response) = tokio_tungstenite::client_async(url, tcp).await?;
                Ok(Link::Ws(Box::new(ws)))
            }
        }
    }

    /// A client whose CONNECT the broker has accepted; with `will`, the
    /// CONNECT has the Will of [`will_of`].
    async fn client(
        &self,
        listener: Listener,
        version: Version,
        client_id: &str,
        will: bool,
    ) -> Result<Link, TestError> {
        let (topic, message) = will_of(client_id);
        let will = will.then_some((topic.as_str(), message));
        let mut link = self.link(listener).await?;
        link.send(&version.connect(client_id, will)).await?;
        let connack = link.next().await?.ok_or("closed instead of a CONNACK")?;
        // CONNACK with the code that accepts the connection in its fourth
        // byte: Reason Code 0x00 (5.0 §3.2.2.2), return code 0 (3.1.1
        // §3.2.2.3).
        assert_eq!(
            (connack.first(), connack.get(3)),
            (Some(&0x20), Some(&0x00)),
            "{connack:02x?}"
        );
        Ok(link)
    }

    /// A 5.0 client on the TCP listener, subscribed to `filter`.
    async fn subscriber(&self, client_id: &str, filter: &str) -> Result<Link, TestError> {
        let mut link = self
            .client(Listener::Tcp, Version::V5, client_id, false)
            .await?;
        link.subscribe(Version::V5, filter).await?;
        Ok(link)
    }
}

// ---- a subscriber that does not read ------------------------------------------------

/// How many messages of 1 MiB the publisher sends: four times what waits for
/// one connection at most.
const MESSAGES: usize = 4 * QUEUED_AT_MOST / MIB;

/// A client subscribes and then does not read, while a publisher sends 64
/// messages of 1 MiB at `QoS` 0 (5.0 §4.3.1, 3.1.1 §4.3.1). The listeners do
/// not hold all of that for it: its connection is closed and its Will is
/// published. A second subscriber, which reads, gets every message in the
/// order it was published, and the publisher is served all along. Then the
/// client identifier of the first subscriber connects again.
async fn a_subscriber_that_does_not_read_is_closed(
    listener: Listener,
    version: Version,
) -> TestResult {
    let broker = listeners().await?;
    let mut wills = broker.subscriber("wills", "gone/#").await?;
    let mut reading = broker.subscriber("reading", "data").await?;
    let mut silent = broker.client(listener, version, "silent", true).await?;
    silent.subscribe(version, "data").await?;
    // From here on the silent subscriber does not read.

    let mut publisher = broker
        .client(Listener::Tcp, Version::V5, "publisher", false)
        .await?;
    let started = Instant::now();
    for number in 0..MESSAGES {
        let message = large_message(number);
        publisher.send(&message).await?;
        reading
            .expect(&format!("message {number}"), &message)
            .await?;
    }
    publisher.expect_served().await?;
    // The broker does not wait for the subscriber that does not read: the
    // whole exchange is done long before the upper bound of one step.
    let took = started.elapsed();
    assert!(took < WAIT, "the publisher was held up for {took:?}");

    // The Will of the silent subscriber, once, and nothing else.
    wills
        .expect("the Will of the subscriber", &will_message("silent"))
        .await?;
    wills.expect_served().await?;

    // Its network connection is closed. Before that it was sent what the
    // listeners had taken for it, which is not everything.
    let received = silent.rest().await?;
    assert!(
        received < MESSAGES * MIB,
        "{received} bytes for the subscriber that does not read"
    );
    silent.expect_network_connection_closed().await?;

    // The client identifier connects again and is served, and so are the
    // others.
    let mut again = broker.client(listener, version, "silent", false).await?;
    again.subscribe(version, "data").await?;
    let message = large_message(MESSAGES);
    publisher.send(&message).await?;
    reading.expect("the message after", &message).await?;
    let delivered = again.next().await?.ok_or("closed instead of a message")?;
    assert_eq!(delivered.first().map(|first| first >> 4), Some(3));
    again.expect_served().await?;
    reading.expect_served().await?;
    publisher.expect_served().await?;
    wills.expect_served().await
}

#[tokio::test]
async fn tcp_v5_a_subscriber_that_does_not_read_is_closed() -> TestResult {
    a_subscriber_that_does_not_read_is_closed(Listener::Tcp, Version::V5).await
}

#[tokio::test]
async fn tcp_v311_a_subscriber_that_does_not_read_is_closed() -> TestResult {
    a_subscriber_that_does_not_read_is_closed(Listener::Tcp, Version::V311).await
}

#[tokio::test]
async fn tls_v5_a_subscriber_that_does_not_read_is_closed() -> TestResult {
    a_subscriber_that_does_not_read_is_closed(Listener::Tls, Version::V5).await
}

#[tokio::test]
async fn tls_v311_a_subscriber_that_does_not_read_is_closed() -> TestResult {
    a_subscriber_that_does_not_read_is_closed(Listener::Tls, Version::V311).await
}

#[tokio::test]
async fn websocket_v5_a_subscriber_that_does_not_read_is_closed() -> TestResult {
    a_subscriber_that_does_not_read_is_closed(Listener::Ws, Version::V5).await
}

#[tokio::test]
async fn websocket_v311_a_subscriber_that_does_not_read_is_closed() -> TestResult {
    a_subscriber_that_does_not_read_is_closed(Listener::Ws, Version::V311).await
}

// ---- answers that are not read ------------------------------------------------------

/// How many bytes of PINGREQ a client sends in bulk: 1 MiB, which is
/// 524 288 packets. An answer that waits takes far more memory than its two
/// bytes on the wire, and the answers to all of them are several times
/// what waits for one connection at most.
const PINGREQ_BYTES: usize = MIB;

/// A client sends PINGREQ after PINGREQ and does not read. Every PINGREQ has
/// a PINGRESP for an answer (5.0 `[MQTT-3.12.4-1]`, 3.1.1
/// `[MQTT-3.12.4-1]`), and an answer that is not read waits like any other
/// packet for the client: the connection is closed before all of them have
/// been answered, and the Will is published.
///
/// The sockets have small buffers ([`SMALL_SOCKET_BUFFER`]): the answers
/// wait at the listeners, where they are counted, and not in the system.
async fn pingreq_sent_without_reading_the_answers_ends_the_connection(
    version: Version,
) -> TestResult {
    let broker = listeners_with_small_socket_buffers().await?;
    let mut wills = broker.subscriber("wills", "gone/#").await?;
    let mut client = broker
        .client(Listener::Tcp, version, "pinging", true)
        .await?;
    let Link::Tcp(stream) = &mut client else {
        return Err("not a TCP connection".into());
    };
    // The broker may close the connection while the rest is being written;
    // the write fails then, and that is not looked at.
    let bulk = PINGREQ.repeat(PINGREQ_BYTES / PINGREQ.len());
    let _ = within("sending the PINGREQ packets", stream.write_all(&bulk)).await?;

    wills
        .expect("the Will of the client", &will_message("pinging"))
        .await?;
    let answered = client.rest().await?;
    assert!(
        answered < PINGREQ_BYTES,
        "{answered} bytes of PINGRESP for {PINGREQ_BYTES} bytes of PINGREQ"
    );
    client.expect_network_connection_closed().await?;

    broker
        .client(Listener::Tcp, version, "pinging", false)
        .await?
        .expect_served()
        .await?;
    wills.expect_served().await
}

#[tokio::test]
async fn v5_pingreq_sent_without_reading_the_answers_ends_the_connection() -> TestResult {
    pingreq_sent_without_reading_the_answers_ends_the_connection(Version::V5).await
}

#[tokio::test]
async fn v311_pingreq_sent_without_reading_the_answers_ends_the_connection() -> TestResult {
    pingreq_sent_without_reading_the_answers_ends_the_connection(Version::V311).await
}

/// The same over WebSocket, with all the PINGREQ in one binary message (5.0
/// `[MQTT-6.0.0-2]`, 3.1.1 `[MQTT-6.0.0-2]`). The listener serves them one
/// after the other, and the answers wait for a client that does not read.
async fn pingreq_in_one_websocket_message_ends_the_connection(version: Version) -> TestResult {
    let broker = listeners_with_small_socket_buffers().await?;
    let mut wills = broker.subscriber("wills", "gone/#").await?;
    let mut client = broker
        .client(Listener::Ws, version, "pinging", true)
        .await?;
    let Link::Ws(ws) = &mut client else {
        return Err("not a WebSocket connection".into());
    };
    let bulk = PINGREQ.repeat(PINGREQ_BYTES / PINGREQ.len());
    let _ = within("sending the message", ws.send(Message::Binary(bulk.into()))).await?;

    wills
        .expect("the Will of the client", &will_message("pinging"))
        .await?;
    let answered = client.rest().await?;
    assert!(
        answered < PINGREQ_BYTES,
        "{answered} bytes of PINGRESP for {PINGREQ_BYTES} bytes of PINGREQ"
    );
    client.expect_network_connection_closed().await?;

    broker
        .client(Listener::Ws, version, "pinging", false)
        .await?
        .expect_served()
        .await?;
    wills.expect_served().await
}

#[tokio::test]
async fn v5_pingreq_in_one_websocket_message_ends_the_connection() -> TestResult {
    pingreq_in_one_websocket_message_ends_the_connection(Version::V5).await
}

#[tokio::test]
async fn v311_pingreq_in_one_websocket_message_ends_the_connection() -> TestResult {
    pingreq_in_one_websocket_message_ends_the_connection(Version::V311).await
}

// ---- a packet in front of one that is not taken -------------------------------------

/// A 5.0 PUBLISH with both `QoS` bits set: a Malformed Packet (5.0
/// `[MQTT-3.3.1-4]`).
const MALFORMED: [u8; 8] = [0x36, 0x06, 0x00, 0x01, b't', 0x00, 0x01, 0x00];

/// A 5.0 SUBSCRIBE (§3.8) with 1025 topic filters "a": one more than the
/// listeners take in one packet by default.
fn subscribe_above_the_limit() -> Vec<u8> {
    let mut body = vec![0x00, 0x02, 0x00];
    for _ in 0..1025 {
        body.extend_from_slice(&[0x00, 0x01, b'a', 0x00]);
    }
    packet(0x82, &body)
}

/// The DISCONNECT a 5.0 client is sent for a packet above a limit of the
/// listeners: Reason Code 0x97, Quota exceeded, and an empty property block
/// (5.0 §3.14).
const QUOTA_EXCEEDED: [u8; 4] = [0xe0, 0x02, 0x97, 0x00];

/// A 5.0 client sends two packets in one write, over WebSocket in one
/// binary message: a PUBLISH, and behind it a packet the listeners do not
/// take. The PUBLISH is served like any other and its subscriber gets it.
/// Then the connection ends as it does for the second packet on its own:
/// after `answer` if there is one, and with the Will.
async fn a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(
    listener: Listener,
    not_taken: &[u8],
    answer: Option<&[u8]>,
) -> TestResult {
    let broker = listeners().await?;
    let mut watcher = broker.subscriber("watcher", "#").await?;
    let mut lamp = broker.client(listener, Version::V5, "lamp", true).await?;
    let message = Version::V5.publish("from/lamp", b"on", false);
    lamp.send(&[&message[..], not_taken].concat()).await?;

    watcher.expect("the message in front", &message).await?;
    watcher
        .expect("the Will of the client", &will_message("lamp"))
        .await?;
    if let Some(answer) = answer {
        lamp.expect("the DISCONNECT", answer).await?;
    }
    assert_eq!(lamp.next().await?, None);
    watcher.expect_served().await
}

#[tokio::test]
async fn tcp_a_publish_in_front_of_a_malformed_packet_is_delivered() -> TestResult {
    a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(Listener::Tcp, &MALFORMED, None)
        .await
}

#[tokio::test]
async fn tls_a_publish_in_front_of_a_malformed_packet_is_delivered() -> TestResult {
    a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(Listener::Tls, &MALFORMED, None)
        .await
}

#[tokio::test]
async fn websocket_a_publish_in_front_of_a_malformed_packet_is_delivered() -> TestResult {
    a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(Listener::Ws, &MALFORMED, None)
        .await
}

#[tokio::test]
async fn tcp_a_publish_in_front_of_a_packet_above_a_limit_is_delivered() -> TestResult {
    a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(
        Listener::Tcp,
        &subscribe_above_the_limit(),
        Some(&QUOTA_EXCEEDED),
    )
    .await
}

#[tokio::test]
async fn tls_a_publish_in_front_of_a_packet_above_a_limit_is_delivered() -> TestResult {
    a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(
        Listener::Tls,
        &subscribe_above_the_limit(),
        Some(&QUOTA_EXCEEDED),
    )
    .await
}

#[tokio::test]
async fn websocket_a_publish_in_front_of_a_packet_above_a_limit_is_delivered() -> TestResult {
    a_publish_in_front_of_a_packet_that_is_not_taken_is_delivered(
        Listener::Ws,
        &subscribe_above_the_limit(),
        Some(&QUOTA_EXCEEDED),
    )
    .await
}

// ---- closing a connection that does not read ----------------------------------------

/// A client subscribes and does not read 12 messages of 1 MiB: less than
/// waits for one connection at most, and more than its socket takes. Then a
/// second connection takes its session over (5.0 `[MQTT-3.1.4-3]`, 3.1.1
/// `[MQTT-3.1.4-2]`). The writer of the first connection cannot write what
/// is queued, the DISCONNECT included; the network connection is given up
/// all the same.
async fn a_connection_that_does_not_read_is_given_up_when_its_session_is_taken_over(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> TestResult {
    let client_id = format!("{listener:?}-{version:?}");
    let topic = format!("data/{client_id}");
    let mut reading = broker
        .subscriber(&format!("reading-{client_id}"), &topic)
        .await?;
    let mut silent = broker.client(listener, version, &client_id, false).await?;
    silent.subscribe(version, &topic).await?;
    let payload = vec![0x5a; MIB];
    let message = Version::V5.publish(&topic, &payload, false);
    for number in 0..12 {
        reading.send(&message).await?;
        reading
            .expect(&format!("message {number}"), &message)
            .await?;
    }

    let mut new = broker.client(listener, version, &client_id, false).await?;
    silent.expect_network_connection_closed().await?;
    new.expect_served().await?;
    reading.expect_served().await
}

#[tokio::test]
async fn a_connection_that_does_not_read_is_given_up_when_its_session_is_taken_over_on_every_listener()
-> TestResult {
    let broker = listeners().await?;
    let cases = CLIENTS.map(|(listener, version)| {
        a_connection_that_does_not_read_is_given_up_when_its_session_is_taken_over(
            &broker, listener, version,
        )
    });
    futures_util::future::try_join_all(cases).await?;
    Ok(())
}

/// DISCONNECT as a client sends it at the end of a session: the same two
/// bytes in both versions (5.0 §3.14 with Remaining Length 0, which stands
/// for Reason Code 0x00; 3.1.1 §3.14).
const DISCONNECT: [u8; 2] = [0xe0, 0x00];

/// A client subscribes, does not read 12 messages of 1 MiB and then sends a
/// DISCONNECT. The connection is closed on the client's own wish, and the
/// writer of the connection cannot write what is still queued; the network
/// connection is given up all the same.
async fn a_connection_that_does_not_read_is_given_up_when_its_client_disconnects(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> TestResult {
    let client_id = format!("leaving-{listener:?}-{version:?}");
    let topic = format!("data/{client_id}");
    let mut reading = broker
        .subscriber(&format!("reading-{client_id}"), &topic)
        .await?;
    let mut silent = broker.client(listener, version, &client_id, false).await?;
    silent.subscribe(version, &topic).await?;
    let payload = vec![0x5a; MIB];
    let message = Version::V5.publish(&topic, &payload, false);
    for number in 0..12 {
        reading.send(&message).await?;
        reading
            .expect(&format!("message {number}"), &message)
            .await?;
    }

    silent.send(&DISCONNECT).await?;
    silent.expect_network_connection_closed().await?;
    // The client identifier connects again and is served.
    broker
        .client(listener, version, &client_id, false)
        .await?
        .expect_served()
        .await?;
    reading.expect_served().await
}

#[tokio::test]
async fn a_connection_that_does_not_read_is_given_up_when_its_client_disconnects_on_every_listener()
-> TestResult {
    let broker = listeners().await?;
    let cases = CLIENTS.map(|(listener, version)| {
        a_connection_that_does_not_read_is_given_up_when_its_client_disconnects(
            &broker, listener, version,
        )
    });
    futures_util::future::try_join_all(cases).await?;
    Ok(())
}

// ---- a burst that fits --------------------------------------------------------------

/// How many retained messages wait for a new subscriber, and the size of the
/// payload of each: together 5000 KiB of payload, a third of what waits for
/// one connection at most.
const RETAINED: usize = 5000;
const RETAINED_PAYLOAD: usize = 1024;

/// A client subscribes to a topic filter that matches 5000 retained
/// messages. The broker sends them all at once (5.0 `[MQTT-3.3.1-9]`, 3.1.1
/// `[MQTT-3.3.1-6]`); the client reads, gets every one of them and stays
/// connected. What waits for a connection is limited, and this has to fit.
async fn retained_messages_sent_at_once_are_all_delivered(
    broker: &Listeners,
    listener: Listener,
    version: Version,
) -> TestResult {
    let client_id = format!("{listener:?}-{version:?}");
    let mut client = broker.client(listener, version, &client_id, false).await?;
    client.send(&version.subscribe("state/#")).await?;
    let mut topics = BTreeSet::new();
    let mut granted = false;
    while topics.len() < RETAINED || !granted {
        let frame = client.next().await?.ok_or("closed instead of a packet")?;
        if frame == version.suback() {
            granted = true;
            continue;
        }
        // A PUBLISH with the RETAIN flag: the fixed header, then the topic
        // name as a length-prefixed field.
        assert_eq!(frame.first(), Some(&0x31), "{:02x?}", frame.get(..16));
        assert!(frame.len() > RETAINED_PAYLOAD);
        let name = frame.get(5..15).ok_or("a PUBLISH without a topic name")?;
        topics.insert(String::from_utf8(name.to_vec())?);
    }
    let expected: BTreeSet<String> = (0..RETAINED).map(|n| format!("state/{n:04}")).collect();
    assert!(topics == expected, "{} topics", topics.len());
    client.expect_served().await
}

#[tokio::test]
async fn retained_messages_sent_at_once_are_all_delivered_on_every_listener() -> TestResult {
    let broker = listeners().await?;
    let mut publisher = broker
        .client(Listener::Tcp, Version::V5, "publisher", false)
        .await?;
    let payload = vec![0x5a; RETAINED_PAYLOAD];
    let mut retained = Vec::new();
    for number in 0..RETAINED {
        let topic = format!("state/{number:04}");
        retained.extend(Version::V5.publish(&topic, &payload, true));
    }
    publisher.send(&retained).await?;
    // The PINGREQ is answered when the broker has dealt with all of them.
    publisher.expect_served().await?;

    for (listener, version) in CLIENTS {
        retained_messages_sent_at_once_are_all_delivered(&broker, listener, version).await?;
    }
    publisher.expect_served().await
}

// ---- the settings -------------------------------------------------------------------

#[test]
fn what_waits_for_a_connection_is_16_mib_and_closing_takes_5_seconds_unless_set() -> TestResult {
    assert_eq!(DEFAULT_MAX_QUEUED_BYTES, QUEUED_AT_MOST);
    assert_eq!(
        DEFAULT_MAX_QUEUED_BYTES,
        2 * usize::try_from(DEFAULT_MAX_PACKET_SIZE)?
    );
    assert_eq!(DEFAULT_CLOSE_TIMEOUT, Duration::from_secs(5));
    let server = Server::new(open_broker());
    assert_eq!(server.max_queued_bytes(), DEFAULT_MAX_QUEUED_BYTES);
    assert_eq!(server.close_timeout(), DEFAULT_CLOSE_TIMEOUT);

    let server = server
        .with_max_queued_bytes(4096)
        .with_close_timeout(Duration::from_millis(250));
    assert_eq!(server.max_queued_bytes(), 4096);
    assert_eq!(server.close_timeout(), Duration::from_millis(250));
    // The other limits are not touched by them.
    assert_eq!(server.max_packet_size(), DEFAULT_MAX_PACKET_SIZE);
    assert_eq!(server.max_properties(), DEFAULT_MAX_PROPERTIES);
    assert_eq!(server.max_topic_filters(), DEFAULT_MAX_TOPIC_FILTERS);
    assert_eq!(server.connect_timeout(), DEFAULT_CONNECT_TIMEOUT);

    // No room at all is taken as room for one byte: one packet at a time.
    // A time of zero is taken as it is.
    let server = server
        .with_max_queued_bytes(0)
        .with_close_timeout(Duration::ZERO);
    assert_eq!(server.max_queued_bytes(), 1);
    assert_eq!(server.close_timeout(), Duration::ZERO);
    Ok(())
}

/// The clients of the tests of the settings, all 5.0 on the TCP listener.
struct Unread {
    /// Subscribed to the Wills.
    wills: Link,
    /// Publishes to "data" and is subscribed to it.
    publisher: Link,
    /// Subscribed to "data", with a Will, and does not read.
    silent: Link,
}

impl Unread {
    async fn at(broker: &Listeners) -> Result<Self, TestError> {
        let wills = broker.subscriber("wills", "gone/#").await?;
        let publisher = broker.subscriber("publisher", "data").await?;
        let mut silent = broker
            .client(Listener::Tcp, Version::V5, "silent", true)
            .await?;
        silent.subscribe(Version::V5, "data").await?;
        Ok(Self {
            wills,
            publisher,
            silent,
        })
    }

    /// Publish the messages `numbers` of [`large_message`], 1 MiB each. The
    /// publisher reads every one of them back before it sends the next.
    async fn publish(&mut self, numbers: Range<usize>) -> TestResult {
        for number in numbers {
            let message = large_message(number);
            self.publisher.send(&message).await?;
            self.publisher
                .expect(&format!("message {number}"), &message)
                .await?;
        }
        Ok(())
    }

    /// The subscriber that did not read now reads the messages `numbers`,
    /// in order.
    async fn read(&mut self, numbers: Range<usize>) -> TestResult {
        for number in numbers {
            self.silent
                .expect(&format!("message {number}"), &large_message(number))
                .await?;
        }
        Ok(())
    }
}

/// How many messages of 1 MiB the tests of a small limit send: 14 MiB, less
/// than waits for one connection by default, and more than a limit of 2 MiB
/// and a socket take together.
const FEWER_MESSAGES: usize = 14;

#[tokio::test]
async fn what_fits_waits_until_the_client_reads_it() -> TestResult {
    // The default limit of 16 MiB: 14 messages of 1 MiB wait for a
    // subscriber that does not read. When it reads, it gets all of them in
    // order and is served; no Will was published.
    let broker = listeners().await?;
    let mut clients = Unread::at(&broker).await?;
    clients.publish(0..FEWER_MESSAGES).await?;
    clients.read(0..FEWER_MESSAGES).await?;
    clients.silent.expect_served().await?;
    clients.wills.expect_served().await
}

#[tokio::test]
async fn a_set_limit_closes_a_connection_that_does_not_read_sooner() -> TestResult {
    // 2 MiB instead of 16: the same 14 messages do not all wait.
    let server = Server::new(open_broker()).with_max_queued_bytes(2 * MIB);
    let broker = listeners_of(server).await?;
    let mut clients = Unread::at(&broker).await?;
    clients.publish(0..FEWER_MESSAGES).await?;
    clients
        .wills
        .expect("the Will of the subscriber", &will_message("silent"))
        .await?;
    let received = clients.silent.rest().await?;
    assert!(
        received < FEWER_MESSAGES * MIB,
        "{received} bytes for the subscriber that does not read"
    );
    clients.silent.expect_network_connection_closed().await?;
    clients.publisher.expect_served().await?;
    clients.wills.expect_served().await
}

#[tokio::test]
async fn a_larger_set_limit_holds_what_the_default_one_does_not() -> TestResult {
    // 128 MiB instead of 16: the 64 messages of 1 MiB that close the
    // connection of a subscriber by default all wait until it reads.
    let server = Server::new(open_broker()).with_max_queued_bytes(128 * MIB);
    let broker = listeners_of(server).await?;
    let mut clients = Unread::at(&broker).await?;
    clients.publish(0..MESSAGES).await?;
    clients.read(0..MESSAGES).await?;
    clients.silent.expect_served().await?;
    clients.wills.expect_served().await
}

#[tokio::test]
async fn a_set_close_timeout_is_how_long_a_connection_that_does_not_read_is_held() -> TestResult {
    // One second instead of five (and a limit of 2 MiB, as above).
    let server = Server::new(open_broker())
        .with_max_queued_bytes(2 * MIB)
        .with_close_timeout(Duration::from_secs(1));
    let broker = listeners_of(server).await?;
    let mut clients = Unread::at(&broker).await?;
    clients.publish(0..FEWER_MESSAGES).await?;
    // The Will is published when the connection is to be closed. Its writer
    // cannot write, so the socket is closed one second later.
    clients
        .wills
        .expect("the Will of the subscriber", &will_message("silent"))
        .await?;
    // Four seconds later - three more than it takes, and one less than it
    // would take by default - the socket is gone: a write to it is answered
    // with a reset, and the write after that fails.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let Link::Tcp(stream) = &mut clients.silent else {
        return Err("not a TCP connection".into());
    };
    let _ = stream.write_all(&PINGREQ).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let late = stream.write_all(&PINGREQ).await;
    assert!(late.is_err(), "the socket is still open");
    clients.publisher.expect_served().await
}

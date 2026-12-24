// SPDX-License-Identifier: Apache-2.0
//! Devices of both versions on every listener, and the two ways in which their
//! connection stalls.

use super::{TestError, TestResult, within};
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::tls::acceptor_from_pem;
use futures_util::{SinkExt, StreamExt};
use socket2::{SockFilter, SockRef, Socket};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// The same two bytes in both versions (§3.12, §3.13).
const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];

/// What the socket of a device that does not read is asked for as its receive
/// buffer, in bytes.
const SMALL: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listener {
    Tcp,
    Tls,
    Ws,
}

/// Apart from the CONNECT, the two differ here in the property blocks of 5.0,
/// which are empty: one byte, the Property Length 0 (5.0 §2.2.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V5,
    V311,
}

#[derive(Clone, Copy, Debug)]
pub struct Kind {
    pub listener: Listener,
    pub version: Version,
}

const fn kind(listener: Listener, version: Version) -> Kind {
    Kind { listener, version }
}

pub const KINDS: [Kind; 6] = [
    kind(Listener::Tcp, Version::V5),
    kind(Listener::Tcp, Version::V311),
    kind(Listener::Tls, Version::V5),
    kind(Listener::Tls, Version::V311),
    kind(Listener::Ws, Version::V5),
    kind(Listener::Ws, Version::V311),
];

/// How the connection of a device stalls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stall {
    /// Nothing that is sent to it arrives, as if it had lost its Wi-Fi: a filter
    /// on its socket takes no segment (socket(7), `SO_ATTACH_FILTER`).
    OutOfReach,
    /// It is there and does not read, and its socket takes only a little.
    ReadsNothing,
}

pub const STALLS: [Stall; 2] = [Stall::OutOfReach, Stall::ReadsNothing];

/// A filter that takes 0 bytes of everything: `BPF_RET | BPF_K`.
const NOTHING: SockFilter = SockFilter::new(0x06, 0, 0, 0);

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

/// A field with a length of two bytes in front (5.0 §1.5.4, 3.1.1 §1.5.3).
fn field(bytes: &[u8]) -> Vec<u8> {
    let length = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    [&length.to_be_bytes()[..], bytes].concat()
}

impl Version {
    const fn no_properties(self) -> &'static [u8] {
        match self {
            Self::V5 => &[0x00],
            Self::V311 => &[],
        }
    }

    /// CONNECT (§3.1) with Clean Start or Clean Session, Keep Alive 0, and a Will
    /// at `gone/<name>`.
    fn connect(self, name: &str) -> Vec<u8> {
        let level = match self {
            Self::V5 => 0x05,
            Self::V311 => 0x04,
        };
        let none = self.no_properties();
        let will = field(format!("gone/{name}").as_bytes());
        let head = [&field(b"MQTT")[..], &[level, 0x06, 0x00, 0x00], none].concat();
        let payload = [&field(name.as_bytes())[..], none, &will, &field(b"lost")].concat();
        packet(0x10, &[head, payload].concat())
    }

    /// SUBSCRIBE to one topic filter at `QoS` 0, packet identifier 1 (§3.8), and
    /// the SUBACK that grants it (§3.9).
    fn subscribe(self, filter: &str) -> (Vec<u8>, Vec<u8>) {
        let head = [&[0x00, 0x01], self.no_properties()].concat();
        let subscribe = [&head[..], &field(filter.as_bytes()), &[0x00]].concat();
        (
            packet(0x82, &subscribe),
            packet(0x90, &[&head[..], &[0x00]].concat()),
        )
    }

    /// The topic and the payload of a PUBLISH at `QoS` 0 (§3.3), and how many
    /// seconds are left of it: the one property it can have (5.0 §3.3.2.3.3).
    fn message(self, packet: &[u8]) -> Result<(String, String, Option<u32>), TestError> {
        let Some(0x30) = packet.first() else {
            return Err(format!("no PUBLISH: {:02x?}", &packet[..packet.len().min(8)]).into());
        };
        let digits = packet[1..].iter().take_while(|&&digit| digit & 0x80 != 0);
        let body = &packet[digits.count() + 2..];
        let (length, rest) = body.split_first_chunk::<2>().ok_or("no topic")?;
        let length = usize::from(u16::from_be_bytes(*length));
        let (topic, rest) = rest.split_at_checked(length).ok_or("half a topic")?;
        let (left, payload) = match (self, rest) {
            (Self::V5, [0x05, 0x02, a, b, c, d, payload @ ..]) => {
                (Some(u32::from_be_bytes([*a, *b, *c, *d])), payload)
            }
            (Self::V5, [0x00, payload @ ..]) | (Self::V311, payload) => (None, payload),
            (Self::V5, _) => return Err("it has other properties".into()),
        };
        Ok((
            String::from_utf8(topic.to_vec())?,
            String::from_utf8(payload.to_vec())?,
            left,
        ))
    }
}

/// A PUBLISH of a 5.0 client at `QoS` 0 that is worth something for `lifetime`
/// seconds: the property 0x02, Message Expiry Interval.
fn publish_for(lifetime: u32, topic: &str, payload: &str) -> Vec<u8> {
    let mut body = field(topic.as_bytes());
    body.extend_from_slice(&[0x05, 0x02]);
    body.extend_from_slice(&lifetime.to_be_bytes());
    body.extend_from_slice(payload.as_bytes());
    packet(0x30, &body)
}

// ---- connections ------------------------------------------------------------------

/// What carries the bytes of a device.
trait Stream: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<S: AsyncRead + AsyncWrite + Unpin + Send + Sync> Stream for S {}

enum Link {
    Bytes(Box<dyn Stream>),
    /// One packet in each binary message.
    Messages(Box<WebSocketStream<TcpStream>>),
}

impl Link {
    async fn send(&mut self, packet: &[u8]) -> TestResult {
        match self {
            Self::Bytes(stream) => {
                stream.write_all(packet).await?;
                stream.flush().await?;
            }
            Self::Messages(ws) => ws.send(Message::Binary(packet.to_vec().into())).await?,
        }
        Ok(())
    }

    /// The next packet, or `None` when the connection has ended, however that
    /// shows.
    async fn next(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Bytes(stream) => read_packet(stream).await.ok(),
            Self::Messages(ws) => match ws.next().await {
                Some(Ok(Message::Binary(packet))) => Some(packet.to_vec()),
                _ => None,
            },
        }
    }
}

async fn read_packet(stream: &mut Box<dyn Stream>) -> io::Result<Vec<u8>> {
    let mut packet = vec![stream.read_u8().await?];
    let mut remaining = 0_usize;
    for shift in [0, 7, 14, 21] {
        let digit = stream.read_u8().await?;
        packet.push(digit);
        remaining |= usize::from(digit & 0x7f) << shift;
        if digit & 0x80 == 0 {
            break;
        }
    }
    let start = packet.len();
    packet.resize(start + remaining, 0);
    stream.read_exact(&mut packet[start..]).await?;
    Ok(packet)
}

/// A device that is connected.
pub struct Device {
    pub name: String,
    pub stall: Stall,
    pub version: Version,
    link: Link,
    /// Its socket, for the filter.
    socket: Socket,
}

impl Device {
    /// Its connection stalls from here on. One that does not read needs nothing
    /// more for it than that nobody asks what it hears.
    pub fn stalls(&self) -> io::Result<()> {
        match self.stall {
            Stall::OutOfReach => self.socket.attach_filter(&[NOTHING]),
            Stall::ReadsNothing => Ok(()),
        }
    }

    /// It is back.
    pub fn goes_on(&self) -> io::Result<()> {
        match self.stall {
            Stall::OutOfReach => self.socket.detach_filter(),
            Stall::ReadsNothing => Ok(()),
        }
    }

    /// The payloads it hears until its connection has ended, without the
    /// pictures. If the connection goes on, "served" is the last one. A payload has
    /// "for a while" behind it when the device is told that some of its time is
    /// left, and not all of an hour.
    pub async fn hears_to_the_end(&mut self) -> Result<Vec<String>, TestError> {
        // A system that is done with a connection says so to whoever sends
        // something. One that has heard that already sends nothing.
        let _ = self.link.send(&PINGREQ).await;
        let mut heard = Vec::new();
        while let Some(packet) = within("the end of a connection", self.link.next()).await? {
            if packet == PINGRESP {
                heard.push("served".to_owned());
                break;
            }
            let (topic, payload, left) = self.version.message(&packet)?;
            match left {
                _ if topic.ends_with("/picture") => {}
                None => heard.push(payload),
                Some(1..3600) => heard.push(format!("{payload} for a while")),
                Some(left) => heard.push(format!("{payload} for {left}")),
            }
        }
        Ok(heard)
    }

    /// Publish something that is worth something for `lifetime` seconds.
    pub async fn says_for(&mut self, lifetime: u32, topic: &str, payload: &str) -> TestResult {
        self.link.send(&publish_for(lifetime, topic, payload)).await
    }

    /// PINGREQ is answered next.
    pub async fn is_served(&mut self) -> TestResult {
        self.link.send(&PINGREQ).await?;
        let answer = within("the answer to a PINGREQ", self.link.next()).await?;
        assert_eq!(answer.as_deref(), Some(&PINGRESP[..]), "{}", self.name);
        Ok(())
    }
}

/// A TCP, a TLS and a WebSocket listener of one server.
pub struct Listeners {
    tcp: SocketAddr,
    tls: SocketAddr,
    ws: SocketAddr,
    connector: TlsConnector,
}

impl Listeners {
    pub async fn of(server: Server) -> Result<Self, TestError> {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
        let acceptor = acceptor_from_pem(&cert.cert.pem(), &cert.signing_key.serialize_pem())?;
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
        let listeners = Self {
            tcp: tcp.local_addr()?,
            tls: tls.local_addr()?,
            ws: ws.local_addr()?,
            connector: TlsConnector::from(Arc::new(config)),
        };
        tokio::spawn(async move {
            tokio::join!(
                server.serve_tcp(tcp),
                server.serve_tls(tls, acceptor),
                server.serve_ws(ws)
            )
        });
        Ok(listeners)
    }

    /// A device that will stall like that, and listens to what is below its name.
    pub async fn device(&self, kind: Kind, stall: Stall) -> Result<Device, TestError> {
        let Kind { listener, version } = kind;
        let name = format!("{listener:?}-{version:?}-{stall:?}");
        let mut device = self.link(listener, version, &name, stall).await?;
        let (subscribe, suback) = version.subscribe(&format!("{name}/#"));
        device.link.send(&subscribe).await?;
        let answer = within("a SUBACK", device.link.next()).await?;
        assert_eq!(answer, Some(suback), "{name}");
        Ok(device)
    }

    /// A device that is connected as `name` and listens to nothing.
    pub async fn connect(
        &self,
        listener: Listener,
        version: Version,
        name: &str,
    ) -> Result<Device, TestError> {
        self.link(listener, version, name, Stall::OutOfReach).await
    }

    async fn link(
        &self,
        listener: Listener,
        version: Version,
        name: &str,
        stall: Stall,
    ) -> Result<Device, TestError> {
        let address = match listener {
            Listener::Tcp => self.tcp,
            Listener::Tls => self.tls,
            Listener::Ws => self.ws,
        };
        let socket = TcpSocket::new_v4()?;
        if stall == Stall::ReadsNothing {
            socket.set_recv_buffer_size(SMALL)?;
        }
        let tcp = socket.connect(address).await?;
        tcp.set_nodelay(true)?;
        let socket = SockRef::from(&tcp).try_clone()?;
        let mut link = match listener {
            Listener::Tcp => Link::Bytes(Box::new(tcp)),
            Listener::Tls => {
                let name = ServerName::try_from("localhost")?;
                Link::Bytes(Box::new(self.connector.connect(name, tcp).await?))
            }
            Listener::Ws => {
                let url = format!("ws://{address}/mqtt");
                let (ws, _response) = tokio_tungstenite::client_async(url, tcp).await?;
                Link::Messages(Box::new(ws))
            }
        };
        link.send(&version.connect(name)).await?;
        let connack = within("a CONNACK", link.next()).await?;
        // The code that accepts the connection is the fourth byte (§3.2.2).
        let Some([0x20, _, _, 0x00, ..]) = connack.as_deref() else {
            return Err(format!("{name}: no CONNACK that accepts: {connack:02x?}").into());
        };
        Ok(Device {
            name: name.to_owned(),
            stall,
            version,
            link,
            socket,
        })
    }
}

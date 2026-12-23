// SPDX-License-Identifier: Apache-2.0
//! The sessions of devices over real sockets: how many messages are under way
//! to a client, what it is sent when it comes back, what is kept for it and
//! for how long; and how many retained messages are kept. Compiled only with
//! `--features runtime`.
//!
//! Every test with a [`Version`] runs for both. "5.0" is the OASIS Standard
//! "MQTT Version 5.0" (7 March 2019), "3.1.1" the OASIS Standard "MQTT Version
//! 3.1.1" (29 October 2014); the packets are written out in bytes from their
//! packet layouts. What the broker decides, without sockets, is in `sessions`.
#![cfg(feature = "runtime")]

mod connections;
mod ending;
mod log;
mod message_expiry;
mod retained;
mod under_way;
mod waiting;
mod will_checked;
mod will_delay;

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{LocalClient, Server};
use std::future::Future;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step: a broker that does not answer fails the
/// test instead of hanging it.
const WAIT: Duration = Duration::from_secs(60);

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

/// A field with a length of two bytes in front (5.0 §1.5.4, 3.1.1 §1.5.3).
fn field(bytes: &[u8]) -> Vec<u8> {
    let length = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    [&length.to_be_bytes()[..], bytes].concat()
}

/// The protocol version a client speaks. Apart from the CONNECT, the two
/// differ here in the property blocks of 5.0, which are all empty: one byte,
/// the Property Length 0 (5.0 §2.2.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Version {
    V5,
    V311,
}

const VERSIONS: [Version; 2] = [Version::V5, Version::V311];

impl Version {
    const fn no_properties(self) -> &'static [u8] {
        match self {
            Self::V5 => &[0x00],
            Self::V311 => &[],
        }
    }

    /// CONNECT with Keep Alive 0 for a session that outlasts the connection
    /// and is not started afresh: Clean Start 0 and a Session Expiry Interval
    /// of an hour (5.0 §3.1.2.11.2), Clean Session 0 (3.1.1 §3.1.2.4).
    fn connect(self, client_id: &str) -> Vec<u8> {
        match self {
            Self::V5 => connect_v5(client_id, 3600, &[]),
            Self::V311 => {
                let head = [&field(b"MQTT")[..], &[0x04, 0x00, 0x00, 0x00]].concat();
                packet(0x10, &[head, field(client_id.as_bytes())].concat())
            }
        }
    }

    /// SUBSCRIBE to one topic filter, packet identifier 1 (§3.8), and the
    /// SUBACK that grants it (§3.9).
    fn subscribe(self, filter: &str, qos: u8) -> (Vec<u8>, Vec<u8>) {
        let head = [&[0x00, 0x01], self.no_properties()].concat();
        let subscribe = [&head[..], &field(filter.as_bytes()), &[qos]].concat();
        (
            packet(0x82, &subscribe),
            packet(0x90, &[&head[..], &[qos]].concat()),
        )
    }

    /// PUBLISH (§3.3) with the first header byte `first`, as a subscriber of
    /// this version receives it: 0x32 at `QoS` 1 and 0x34 at `QoS` 2, and 0x08
    /// more with DUP 1. At `QoS` 0 there is no packet identifier.
    fn publish(self, first: u8, topic: &str, packet_id: Option<u16>, payload: &[u8]) -> Vec<u8> {
        let mut body = field(topic.as_bytes());
        body.extend(packet_id.into_iter().flat_map(u16::to_be_bytes));
        body.extend_from_slice(self.no_properties());
        body.extend_from_slice(payload);
        packet(first, &body)
    }
}

/// The CONNECT of a 5.0 client with Clean Start 0 and Keep Alive 0, the Session
/// Expiry Interval `expiry` and `properties` besides, in bytes (5.0
/// §3.1.2.11).
fn connect_v5(client_id: &str, expiry: u32, properties: &[u8]) -> Vec<u8> {
    let expiry = [&[0x11][..], &expiry.to_be_bytes()].concat();
    let properties = [&expiry[..], properties].concat();
    let length = u8::try_from(properties.len()).unwrap_or(u8::MAX);
    let head = [&field(b"MQTT")[..], &[0x05, 0x00, 0x00, 0x00, length]].concat();
    packet(
        0x10,
        &[head, properties, field(client_id.as_bytes())].concat(),
    )
}

/// The first header byte of a PUBLISH.
const QOS_1: u8 = 0x32;
const QOS_2: u8 = 0x34;
const DUP: u8 = 0x08;

/// The packets of the exchanges at `QoS` 1 and 2, the same in both versions: a
/// Reason Code of 0x00 is left out in 5.0 (§3.4.2.1).
const fn ack(first: u8, packet_id: u16) -> [u8; 4] {
    let [high, low] = packet_id.to_be_bytes();
    [first, 0x02, high, low]
}

const PUBACK: u8 = 0x40;
const PUBREC: u8 = 0x50;
const PUBREL: u8 = 0x62;
const PUBCOMP: u8 = 0x70;

const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];

// ---- a home -------------------------------------------------------------------------

/// A server on a port of the loopback interface, and a client inside its
/// process that publishes to the devices.
struct Home {
    address: SocketAddr,
    hub: LocalClient,
}

/// A broker that anyone may use.
fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

impl Home {
    async fn of(server: Server) -> Result<Self, TestError> {
        // Before the server can write to it.
        log::installed();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let hub = server.local_client("hub").await?;
        tokio::spawn(async move { server.serve_tcp(listener).await });
        Ok(Self { address, hub })
    }

    async fn new() -> Result<Self, TestError> {
        Self::of(Server::new(open_broker())).await
    }

    /// Publish `payload` on `topic`.
    async fn say(&self, topic: &str, payload: impl Into<Vec<u8>> + Send, qos: QoS) -> TestResult {
        let publisher = self.hub.publisher();
        publisher.publish(topic, payload.into(), qos).await?;
        Ok(())
    }

    /// [`accepted`], for the server of this home.
    async fn accepted(&self, connect: &[u8]) -> Result<(Device, bool), TestError> {
        accepted(self.address, connect).await
    }

    /// The device `client_id` connects for the first time, and subscribes to
    /// `filter`.
    async fn device(
        &self,
        version: Version,
        client_id: &str,
        filter: &str,
        qos: u8,
    ) -> Result<Device, TestError> {
        let (mut device, session_present) = self.accepted(&version.connect(client_id)).await?;
        assert!(!session_present);
        device.subscribe(version, filter, qos).await?;
        Ok(device)
    }

    /// It comes back to its session.
    async fn returned(&self, version: Version, client_id: &str) -> Result<Device, TestError> {
        let (device, session_present) = self.accepted(&version.connect(client_id)).await?;
        assert!(session_present, "{version:?}");
        Ok(device)
    }
}

/// A network connection to `server` on which `connect` has been accepted, and
/// whether the CONNACK says that the session was there (Session Present, 5.0
/// §3.2.2.1.1, 3.1.1 §3.2.2.2).
async fn accepted(server: SocketAddr, connect: &[u8]) -> Result<(Device, bool), TestError> {
    let stream = TcpStream::connect(server).await?;
    stream.set_nodelay(true)?;
    let mut device = Device(BufReader::new(stream));
    device.send(connect).await?;
    let connack = device.next().await?;
    // The flags are the third byte, the code that accepts the connection the
    // fourth.
    match connack.as_deref() {
        Some([0x20, _, session_present, 0x00, ..]) => Ok((device, *session_present == 1)),
        other => Err(format!("expected a CONNACK that accepts, got {other:02x?}").into()),
    }
}

/// A device's end of its network connection.
struct Device(BufReader<TcpStream>);

impl Device {
    async fn send(&mut self, bytes: &[u8]) -> TestResult {
        within("sending", self.0.write_all(bytes)).await??;
        Ok(())
    }

    /// The next packet from the broker, or `None` once it has closed the
    /// connection.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, TestError> {
        within("the next packet from the broker", self.read()).await?
    }

    async fn read(&mut self) -> Result<Option<Vec<u8>>, TestError> {
        let mut frame = match self.0.read_u8().await {
            Ok(first) => vec![first],
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let mut remaining = 0_usize;
        for shift in [0, 7, 14, 21] {
            let digit = self.0.read_u8().await?;
            frame.push(digit);
            remaining |= usize::from(digit & 0x7f) << shift;
            if digit & 0x80 == 0 {
                break;
            }
        }
        let start = frame.len();
        frame.resize(start + remaining, 0);
        self.0.read_exact(&mut frame[start..]).await?;
        Ok(Some(frame))
    }

    /// The broker's next packet must be exactly `expected`. The failure does
    /// not print large packets whole.
    async fn expect(&mut self, expected: &[u8]) -> TestResult {
        let frame = self.next().await?.ok_or("closed instead of a packet")?;
        if frame == expected {
            return Ok(());
        }
        let begin = |bytes: &[u8]| {
            let shown = &bytes[..bytes.len().min(40)];
            format!("{shown:02x?} ({} bytes)", bytes.len())
        };
        Err(format!("expected {}, got {}", begin(expected), begin(&frame)).into())
    }

    /// PINGREQ must be answered next: the device is served, and nothing else
    /// was on its way to it.
    async fn expect_nothing(&mut self) -> TestResult {
        self.send(&PINGREQ).await?;
        self.expect(&PINGRESP).await
    }

    async fn subscribe(&mut self, version: Version, filter: &str, qos: u8) -> TestResult {
        let (subscribe, suback) = version.subscribe(filter, qos);
        self.send(&subscribe).await?;
        self.expect(&suback).await
    }

    /// The connection ends without a DISCONNECT, and the broker has noticed:
    /// it closes its side.
    async fn lost(mut self) -> TestResult {
        self.0.shutdown().await?;
        while self.next().await?.is_some() {}
        Ok(())
    }
}

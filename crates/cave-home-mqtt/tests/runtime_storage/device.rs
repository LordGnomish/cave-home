// SPDX-License-Identifier: Apache-2.0
//! A device on a real socket, for both versions of the protocol. The packets are
//! written out in bytes from their packet layouts: "5.0" is the OASIS Standard
//! "MQTT Version 5.0" (7 March 2019), "3.1.1" the OASIS Standard "MQTT Version
//! 3.1.1" (29 October 2014).

use super::{TestResult, within};
use std::io::ErrorKind;
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// A control packet: first header byte, the Remaining Length in the
/// variable-length encoding (5.0 §1.5.5, 3.1.1 §2.2.3), then the body.
pub fn packet(first: u8, body: &[u8]) -> Vec<u8> {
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
pub fn field(bytes: &[u8]) -> Vec<u8> {
    let length = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    [&length.to_be_bytes()[..], bytes].concat()
}

/// The protocol version a client speaks. Apart from the CONNECT, the two
/// differ here in the property blocks of 5.0, which are all empty: one byte,
/// the Property Length 0 (5.0 §2.2.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V5,
    V311,
}

pub const VERSIONS: [Version; 2] = [Version::V5, Version::V311];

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
    pub fn connect(self, client_id: &str) -> Vec<u8> {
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
    pub fn subscribe(self, filter: &str, qos: u8) -> (Vec<u8>, Vec<u8>) {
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
    pub fn publish(
        self,
        first: u8,
        topic: &str,
        packet_id: Option<u16>,
        payload: &[u8],
    ) -> Vec<u8> {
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
pub fn connect_v5(client_id: &str, expiry: u32, properties: &[u8]) -> Vec<u8> {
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
pub const QOS_1: u8 = 0x32;
pub const QOS_2: u8 = 0x34;
pub const DUP: u8 = 0x08;

/// The packets of the exchanges at `QoS` 1 and 2, the same in both versions: a
/// Reason Code of 0x00 is left out in 5.0 (§3.4.2.1).
pub const fn ack(first: u8, packet_id: u16) -> [u8; 4] {
    let [high, low] = packet_id.to_be_bytes();
    [first, 0x02, high, low]
}

pub const PUBACK: u8 = 0x40;
pub const PUBREC: u8 = 0x50;
pub const PUBREL: u8 = 0x62;
pub const PUBCOMP: u8 = 0x70;

pub const PINGREQ: [u8; 2] = [0xc0, 0x00];
pub const PINGRESP: [u8; 2] = [0xd0, 0x00];

/// A device's end of its network connection.
pub struct Device(BufReader<TcpStream>);

impl Device {
    /// A network connection to `server`, on which nothing has been sent yet.
    pub async fn open(server: SocketAddr) -> TestResult<Self> {
        let stream = within("connecting", TcpStream::connect(server)).await??;
        stream.set_nodelay(true)?;
        Ok(Self(BufReader::new(stream)))
    }

    /// `client_id` connects to `server`, for a session that is kept. The CONNACK
    /// must say `session_present` (5.0 §3.2.2.1.1, 3.1.1 §3.2.2.2).
    pub async fn connect(
        server: SocketAddr,
        version: Version,
        client_id: &str,
        session_present: bool,
    ) -> TestResult<Self> {
        let mut device = Self::open(server).await?;
        device.send(&version.connect(client_id)).await?;
        let connack = device.next().await?;
        match connack.as_deref() {
            Some([0x20, _, present, 0x00, ..]) if (*present == 1) == session_present => Ok(device),
            other => {
                Err(format!("{client_id}: not the CONNACK there should be: {other:02x?}").into())
            }
        }
    }

    pub async fn send(&mut self, bytes: &[u8]) -> TestResult {
        within("sending", self.0.write_all(bytes)).await??;
        Ok(())
    }

    /// The next packet from the broker, or `None` once it has closed the
    /// connection.
    pub async fn next(&mut self) -> TestResult<Option<Vec<u8>>> {
        within("the next packet from the broker", self.read()).await?
    }

    async fn read(&mut self) -> TestResult<Option<Vec<u8>>> {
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
    pub async fn expect(&mut self, expected: &[u8]) -> TestResult {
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
    pub async fn expect_nothing(&mut self) -> TestResult {
        self.send(&PINGREQ).await?;
        self.expect(&PINGRESP).await
    }

    pub async fn subscribe(&mut self, version: Version, filter: &str, qos: u8) -> TestResult {
        let (subscribe, suback) = version.subscribe(filter, qos);
        self.send(&subscribe).await?;
        self.expect(&suback).await
    }

    /// The connection ends without a DISCONNECT, and the broker has noticed:
    /// it closes its side.
    pub async fn lost(mut self) -> TestResult {
        self.0.shutdown().await?;
        while self.next().await?.is_some() {}
        Ok(())
    }
}

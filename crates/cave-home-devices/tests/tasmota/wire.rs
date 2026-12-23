// SPDX-License-Identifier: Apache-2.0
//! MQTT 3.1.1 as a small device speaks it, in bytes written out from the
//! packet layouts of the OASIS Standard "MQTT Version 3.1.1" (29 October
//! 2014).

use crate::support::{TestError, TestResult};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A two-byte length and the bytes (§1.5.3).
fn field(bytes: &[u8]) -> Result<Vec<u8>, TestError> {
    let length = u16::try_from(bytes.len())?;
    Ok([&length.to_be_bytes(), bytes].concat())
}

/// A control packet: its first byte, the Remaining Length with seven bits in
/// each byte (§2.2.3), and the body.
fn packet(first: u8, body: &[u8]) -> Result<Vec<u8>, TestError> {
    let mut out = vec![first];
    let mut left = body.len();
    loop {
        let digit = u8::try_from(left % 128)?;
        left /= 128;
        if left == 0 {
            out.push(digit);
            break;
        }
        out.push(digit | 0x80);
    }
    out.extend_from_slice(body);
    Ok(out)
}

/// A message as a device hears it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    pub topic: String,
    pub payload: String,
    pub qos: u8,
    pub retained: bool,
}

/// What a device says to the broker when it connects: who it is, and the
/// message that is published for it when it is cut off.
pub struct Hello<'a> {
    pub client_id: &'a str,
    pub will_topic: &'a str,
    pub will_payload: &'a str,
    pub will_is_retained: bool,
}

/// The connection of a device to the broker.
pub struct Wire {
    stream: TcpStream,
    /// What has arrived and is no whole packet yet.
    received: Vec<u8>,
}

impl Wire {
    /// Connect (§3.1) with Clean Session and a Keep Alive of 30 seconds, and
    /// wait for the CONNACK (§3.2).
    pub async fn connect(broker: SocketAddr, hello: &Hello<'_>) -> Result<Self, TestError> {
        let mut wire = Self {
            stream: TcpStream::connect(broker).await?,
            received: Vec::new(),
        };
        // Clean Session, a Will at `QoS` 1, and Will Retain.
        let flags = if hello.will_is_retained { 0x2e } else { 0x0e };
        let mut body = field(b"MQTT")?;
        body.extend_from_slice(&[0x04, flags, 0x00, 0x1e]);
        for text in [hello.client_id, hello.will_topic, hello.will_payload] {
            body.extend(field(text.as_bytes())?);
        }
        wire.stream.write_all(&packet(0x10, &body)?).await?;
        match wire.packet().await? {
            Some((0x20, body)) if body == [0x00, 0x00] => Ok(wire),
            other => Err(format!("no CONNACK that accepts: {other:?}").into()),
        }
    }

    /// Publish at `QoS` 0 (§3.3).
    pub async fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> TestResult {
        let mut body = field(topic.as_bytes())?;
        body.extend_from_slice(payload.as_bytes());
        let first = if retain { 0x31 } else { 0x30 };
        Ok(self.stream.write_all(&packet(first, &body)?).await?)
    }

    /// Subscribe at `QoS` 1 (§3.8), and wait for the SUBACK (§3.9).
    pub async fn subscribe(&mut self, filter: &str) -> TestResult {
        let mut body = vec![0x00, 0x01];
        body.extend(field(filter.as_bytes())?);
        body.push(0x01);
        self.stream.write_all(&packet(0x82, &body)?).await?;
        match self.packet().await? {
            Some((0x90, body)) if body == [0x00, 0x01, 0x01] => Ok(()),
            other => Err(format!("no SUBACK that grants: {other:?}").into()),
        }
    }

    /// Say goodbye (§3.14): the Will is not published then.
    pub async fn disconnect(mut self) -> TestResult {
        self.stream.write_all(&[0xe0, 0x00]).await?;
        // The broker closes the connection, and has done what it does then.
        while self.packet().await?.is_some() {}
        Ok(())
    }

    /// Take in a message that has arrived as `packet`, and acknowledge it
    /// (PUBACK, §3.4).
    pub async fn take_in(&mut self, (first, body): (u8, Vec<u8>)) -> Result<Heard, TestError> {
        if first & 0xf0 != 0x30 {
            return Err(format!("this is no PUBLISH: {first:#x}").into());
        }
        let (length, rest) = body.split_first_chunk::<2>().ok_or("no topic")?;
        let length = usize::from(u16::from_be_bytes(*length));
        let (topic, mut rest) = rest.split_at_checked(length).ok_or("half a topic")?;
        let qos = (first >> 1) & 0x03;
        if qos > 0 {
            let (packet_id, payload) = rest.split_first_chunk::<2>().ok_or("no identifier")?;
            rest = payload;
            let acknowledged = [&[0x40, 0x02], packet_id.as_slice()].concat();
            self.stream.write_all(&acknowledged).await?;
        }
        Ok(Heard {
            topic: String::from_utf8(topic.to_vec())?,
            payload: String::from_utf8(rest.to_vec())?,
            qos,
            retained: first & 0x01 == 1,
        })
    }

    /// The next packet, its first byte and its body, or `None` when the broker
    /// has closed the connection. Nothing is lost when this is dropped before
    /// it is done.
    pub async fn packet(&mut self) -> Result<Option<(u8, Vec<u8>)>, TestError> {
        loop {
            if let Some(packet) = take_packet(&mut self.received) {
                return Ok(Some(packet));
            }
            let mut chunk = [0; 1024];
            match self.stream.read(&mut chunk).await {
                Ok(0) => return Ok(None),
                Ok(length) => self.received.extend_from_slice(&chunk[..length]),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// Take the first packet out of `received` if all of it is there.
fn take_packet(received: &mut Vec<u8>) -> Option<(u8, Vec<u8>)> {
    let first = *received.first()?;
    let mut length = 0;
    let mut start = 1;
    loop {
        let digit = usize::from(*received.get(start)?);
        length += (digit & 0x7f) << (7 * (start - 1));
        start += 1;
        if digit & 0x80 == 0 {
            break;
        }
    }
    let body = received.get(start..start + length)?.to_vec();
    received.drain(..start + length);
    Some((first, body))
}

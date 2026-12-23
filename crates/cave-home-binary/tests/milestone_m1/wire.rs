// SPDX-License-Identifier: Apache-2.0
//! MQTT 3.1.1 as a small device speaks it, in bytes written out from the
//! packet layouts of the OASIS Standard "MQTT Version 3.1.1" (29 October
//! 2014).

use crate::program::{Access, SignIn};
use crate::support::{TestError, TestResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A two-byte length and the bytes (§1.5.3).
fn field(text: &str) -> Result<Vec<u8>, TestError> {
    let length = u16::try_from(text.len())?;
    Ok([&length.to_be_bytes(), text.as_bytes()].concat())
}

/// A control packet: its first byte, the Remaining Length with seven bits in
/// each byte (§2.2.3), and the body.
fn packet(first: u8, body: &[u8]) -> Result<Vec<u8>, TestError> {
    let mut packet = vec![first];
    let mut left = body.len();
    while left > 127 {
        packet.push(u8::try_from(left % 128)? | 0x80);
        left /= 128;
    }
    packet.push(u8::try_from(left)?);
    packet.extend_from_slice(body);
    Ok(packet)
}

/// A message as a device hears it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    pub topic: String,
    pub payload: String,
}

/// The connection of a device to the home.
pub struct Wire {
    stream: TcpStream,
    /// What has arrived and is no whole packet yet.
    received: Vec<u8>,
}

impl Wire {
    /// Connect as `client_id` with what a person has entered (§3.1), a Clean
    /// Session and a Keep Alive of 30 seconds. When the connection breaks off,
    /// the broker says `Offline` on the topic `last_will`, and keeps that.
    pub async fn connect(
        access: &Access,
        client_id: &str,
        last_will: &str,
    ) -> Result<Self, TestError> {
        let mut wire = Self {
            stream: TcpStream::connect(access.broker).await?,
            received: Vec::new(),
        };
        // Protocol name and level 4; the flags are user name, password, Will
        // Retain, a Will at `QoS` 1, and Clean Session.
        let mut body = field("MQTT")?;
        body.extend_from_slice(&[0x04, 0xee, 0x00, 0x1e]);
        let SignIn { name, password } = &access.sign_in;
        for text in [client_id, last_will, "Offline", name, password] {
            body.extend(field(text)?);
        }
        wire.stream.write_all(&packet(0x10, &body)?).await?;
        match wire.packet().await? {
            // CONNACK (§3.2): no session from before, accepted.
            Some((0x20, body)) if body == [0x00, 0x00] => Ok(wire),
            other => Err(format!("it was not let in: {other:?}").into()),
        }
    }

    /// Publish at `QoS` 0 (§3.3).
    pub async fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> TestResult {
        let body = [field(topic)?, payload.as_bytes().to_vec()].concat();
        let first = if retain { 0x31 } else { 0x30 };
        Ok(self.stream.write_all(&packet(first, &body)?).await?)
    }

    /// Subscribe at `QoS` 1 (§3.8), and wait for the SUBACK (§3.9).
    pub async fn subscribe(&mut self, filter: &str) -> TestResult {
        let body = [vec![0x00, 0x01], field(filter)?, vec![0x01]].concat();
        self.stream.write_all(&packet(0x82, &body)?).await?;
        match self.packet().await? {
            Some((0x90, body)) if body == [0x00, 0x01, 0x01] => Ok(()),
            other => Err(format!("no SUBACK that grants: {other:?}").into()),
        }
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
        if first & 0x06 != 0 {
            let (packet_id, payload) = rest.split_first_chunk::<2>().ok_or("no identifier")?;
            rest = payload;
            let acknowledged = [&[0x40, 0x02], packet_id.as_slice()].concat();
            self.stream.write_all(&acknowledged).await?;
        }
        Ok(Heard {
            topic: String::from_utf8(topic.to_vec())?,
            payload: String::from_utf8(rest.to_vec())?,
        })
    }

    /// The next packet, its first byte and its body, or `None` when the home
    /// has closed the connection. Nothing is lost when this is dropped before
    /// it is done.
    pub async fn packet(&mut self) -> Result<Option<(u8, Vec<u8>)>, TestError> {
        loop {
            if let Some(packet) = take_packet(&mut self.received) {
                return Ok(Some(packet));
            }
            let mut chunk = [0; 1024];
            match self.stream.read(&mut chunk).await? {
                0 => return Ok(None),
                length => self.received.extend_from_slice(&chunk[..length]),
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

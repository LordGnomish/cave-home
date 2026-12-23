// SPDX-License-Identifier: Apache-2.0
//! The messages on the update stream of Protect.
//!
//! The stream is not documented by Ubiquiti. How a message is put together was
//! read in `uiprotect` 10.4.1 (MIT, `data/websocket.py`): two parts one behind
//! the other, each with a header of eight bytes
//! ([`ProtectPacketHeader`](super::types::ProtectPacketHeader)). The first part
//! says what has happened to which thing, the second one what is new about it.
//! Either may be compressed (zlib).

use super::types::ProtectPacketHeader;
use crate::error::{Result, UnifiError};
use flate2::read::ZlibDecoder;
use serde::Deserialize;
use serde_json::Value;
use std::fmt;
use std::io::Read;

/// How long one part may be when it is not compressed any more.
const LONGEST: u64 = 4 * 1024 * 1024;

/// JSON is in it. The other formats carry a text or bytes.
const JSON: u8 = 1;

/// The first and the second part of a message.
const ACTION: u8 = 1;
const DATA: u8 = 2;

/// What has happened to a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    /// It is new.
    Add,
    /// Something about it has changed.
    Update,
    /// It is gone.
    Remove,
}

/// One message.
#[derive(Clone, PartialEq, Eq)]
pub struct Update {
    pub action: Action,
    /// What kind of thing it is about: `camera`, `event`, `nvr`.
    pub model: String,
    /// Which one of them.
    pub id: String,
    /// All of it if it is new, and only what has changed otherwise.
    pub data: Value,
}

/// Without what is new about it.
impl fmt::Debug for Update {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Update")
            .field("action", &self.action)
            .field("model", &self.model)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The first part.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    action: Action,
    model_key: String,
    id: String,
}

impl Update {
    /// Read a message.
    ///
    /// # Errors
    /// [`UnifiError::Decode`]: it is not put together like that, or longer
    /// than any that a console sends.
    pub fn parse(message: &[u8]) -> Result<Self> {
        let (head, rest) = part(message, ACTION)?;
        let (data, _) = part(rest, DATA)?;
        let head: Head = serde_json::from_value(head)
            .map_err(|error| UnifiError::unreadable("the head of an update", &error))?;
        Ok(Self {
            action: head.action,
            model: head.model_key,
            id: head.id,
            data,
        })
    }
}

/// The part of this `kind` at the start of `bytes`, and what is behind it.
fn part(bytes: &[u8], kind: u8) -> Result<(Value, &[u8])> {
    let broken = |what: &str| UnifiError::Decode(format!("an update {what}"));
    let header = ProtectPacketHeader::parse(bytes)?;
    if header.packet_type != kind {
        return Err(broken("whose parts are in another order"));
    }
    let end = usize::try_from(header.payload_size)
        .ok()
        .and_then(|size| size.checked_add(ProtectPacketHeader::LEN))
        .ok_or_else(|| broken("with an impossible length"))?;
    let payload = bytes
        .get(ProtectPacketHeader::LEN..end)
        .ok_or_else(|| broken("that is shorter than it says"))?;
    let rest = bytes.get(end..).unwrap_or_default();
    if header.payload_format != JSON {
        return Ok((Value::Null, rest));
    }
    let read = if header.deflated {
        let mut text = Vec::new();
        // One more than allowed, to tell what is too long from what just fits.
        let mut decoder = ZlibDecoder::new(payload).take(LONGEST + 1);
        decoder
            .read_to_end(&mut text)
            .map_err(|error| broken(&format!("that cannot be unpacked: {error}")))?;
        if u64::try_from(text.len()).unwrap_or(u64::MAX) > LONGEST {
            return Err(broken("that is too long"));
        }
        serde_json::from_slice(&text)
    } else {
        serde_json::from_slice(payload)
    };
    let value = read.map_err(|error| UnifiError::unreadable("an update", &error))?;
    Ok((value, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use serde_json::json;
    use std::io::Write;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn packed(kind: u8, format: u8, deflated: bool, payload: &[u8]) -> Vec<u8> {
        let size = u32::try_from(payload.len()).unwrap_or(u32::MAX);
        let mut bytes = vec![kind, format, u8::from(deflated), 0];
        bytes.extend(size.to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    fn deflate(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes)?;
        encoder.finish()
    }

    const HEAD: &[u8] =
        br#"{"action":"update","id":"cam-1","modelKey":"camera","newUpdateId":"u-2"}"#;

    #[test]
    fn a_message_is_read_packed_or_not() -> TestResult {
        let data = br#"{"isMotionDetected":true}"#;
        let plain = [packed(1, 1, false, HEAD), packed(2, 1, false, data)].concat();
        let short = [
            packed(1, 1, true, &deflate(HEAD)?),
            packed(2, 1, true, &deflate(data)?),
        ]
        .concat();
        for message in [plain, short] {
            assert_eq!(
                Update::parse(&message)?,
                Update {
                    action: Action::Update,
                    model: "camera".to_owned(),
                    id: "cam-1".to_owned(),
                    data: json!({"isMotionDetected": true}),
                }
            );
        }
        Ok(())
    }

    /// A text or bytes instead of JSON: there is nothing in it for the home.
    #[test]
    fn another_format_says_nothing_new() -> TestResult {
        let message = [packed(1, 1, false, HEAD), packed(2, 3, false, b"\x00\x01")].concat();
        assert_eq!(Update::parse(&message)?.data, Value::Null);
        Ok(())
    }

    /// A small message can be a very long one when it is unpacked.
    #[test]
    fn what_is_too_long_unpacked_is_an_error() -> TestResult {
        let long = |size: usize| {
            let mut text = vec![b' '; size];
            text.extend(b"{}");
            deflate(&text)
                .map(|text| [packed(1, 1, false, HEAD), packed(2, 1, true, &text)].concat())
        };
        assert_eq!(Update::parse(&long(1024 * 1024)?)?.data, json!({}));
        assert!(Update::parse(&long(5 * 1024 * 1024)?).is_err());
        Ok(())
    }

    #[test]
    fn a_broken_message_is_an_error() {
        let head = packed(1, 1, false, HEAD);
        let mut too_long = packed(2, 1, false, b"{}");
        if let Some(size) = too_long.get_mut(4..8) {
            size.fill(0xff);
        }
        for (what, message) in [
            ("nothing", Vec::new()),
            ("no second part", head.clone()),
            (
                "a length that is not there",
                [head.clone(), too_long].concat(),
            ),
            (
                "the second part first",
                [packed(2, 1, false, b"{}"), head.clone()].concat(),
            ),
            (
                "no JSON",
                [head.clone(), packed(2, 1, false, b"{\"a\":")].concat(),
            ),
            (
                "not packed",
                [head, packed(2, 1, true, b"{\"a\":1}")].concat(),
            ),
            (
                "a head without an id",
                [
                    packed(1, 1, false, br#"{"action":"update","modelKey":"camera"}"#),
                    packed(2, 1, false, b"{}"),
                ]
                .concat(),
            ),
        ] {
            assert!(Update::parse(&message).is_err(), "{what}");
        }
    }

    /// Some kilobytes can become any number of megabytes.
    #[test]
    fn what_becomes_too_long_when_it_is_unpacked_is_an_error() -> TestResult {
        let spaces = deflate(&vec![b' '; 5 * 1024 * 1024])?;
        assert!(spaces.len() < 16 * 1024);
        let message = [packed(1, 1, false, HEAD), packed(2, 1, true, &spaces)].concat();
        let error = Update::parse(&message).err().ok_or("no error")?;
        assert!(error.to_string().contains("too long"), "{error}");
        Ok(())
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The bytes of the file.
//!
//! ```text
//! file     = head record*
//! head     = "cave-home mqtt\0\n" version:u16 crc32(all of that):u32
//! record   = length(body):u32 crc32(length body):u32 body
//! body     = 0x01 length(key):u32 key value    the value of this key from now on
//!          | 0x02 key                          there is none any more
//!          | 0x03 client-id                    nor for the keys of this client's session
//!          | 0x04 written:u64 stopped:u8       everything up to here holds
//! key      = 0x01 topic                        a retained message
//!          | 0x02 client-id                    a Will
//!          | 0x03 length:u16 client-id         a session
//!          | 0x04 length:u16 client-id         its progress
//!          | 0x05 length:u16 client-id number:u64    a message in it
//! ```
//!
//! Numbers have their high byte first. Texts, binary data and properties are
//! written as MQTT writes them (5.0 §1.5, §2.2.2). Every later version of the
//! format has the same head, so that a program can tell a file that is newer
//! than itself from one that is damaged.

use crate::broker::kept::{Change, KeptLeave, KeptMessage, KeptProgress, KeptSession, KeptWill};
use crate::packet::QoS;
use crate::v5::Error;
use crate::v5::packet::{PublishV5, RetainHandling, SubscriptionV5, Will};
use crate::v5::property::{PropertyBlock, decode_properties_within, encode_properties};
use crate::v5::wire::{get_string, get_u8, get_u16, get_u32, put_string, put_u8, put_u16, put_u32};
use bytes::{Buf, BufMut, Bytes, BytesMut};

/// The version of the format this program writes, and the last one it reads.
pub(super) const VERSION: u16 = 1;

const MAGIC: &[u8; 16] = b"cave-home mqtt\0\n";

/// The length of the head of a file.
pub(super) const HEAD: usize = MAGIC.len() + 2 + 4;

/// The length and the checksum in front of a body.
pub(super) const FRONT: usize = 8;

const PUT: u8 = 1;
const REMOVE: u8 = 2;
const ENDED: u8 = 3;
const COMMIT: u8 = 4;

const RETAINED: u8 = 1;
const WILL: u8 = 2;
const SESSION: u8 = 3;
const PROGRESS: u8 = 4;
const MESSAGE: u8 = 5;

/// CRC-32 as in IEEE 802.3, bit by bit for each value of a byte.
const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut byte = 0_u32;
    while byte < 256 {
        let mut crc = byte;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[byte as usize] = crc;
        byte += 1;
    }
    table
};

/// The checksum of `parts`, one behind the other.
pub(super) fn crc32(parts: &[&[u8]]) -> u32 {
    let bytes = parts.iter().copied().flatten();
    !bytes.fold(!0, |crc, byte| {
        (crc >> 8) ^ CRC[usize::from(crc.to_le_bytes()[0] ^ byte)]
    })
}

/// The head of a file of this version.
pub(super) fn head() -> [u8; HEAD] {
    head_of(VERSION)
}

pub(super) fn head_of(version: u16) -> [u8; HEAD] {
    let mut head = [0; HEAD];
    let version = version.to_be_bytes();
    let crc = crc32(&[MAGIC, &version]).to_be_bytes();
    for (to, from) in head.iter_mut().zip([&MAGIC[..], &version, &crc].concat()) {
        *to = from;
    }
    head
}

/// The version in the head of a file, `None` when that is damaged or not a head.
pub(super) fn version_in(head: &[u8; HEAD]) -> Option<u16> {
    let [.., high, low, _, _, _, _] = *head;
    let version = u16::from_be_bytes([high, low]);
    (*head == head_of(version)).then_some(version)
}

/// Put `body` with its length and its checksum behind what is in `out`.
/// Returns how many bytes that are. A body is never so long that its length
/// does not fit: a packet has 256 MiB at most.
pub(super) fn put_record(body: &[u8], out: &mut Vec<u8>) -> usize {
    let length = u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes();
    let crc = crc32(&[&length, body]).to_be_bytes();
    out.extend_from_slice(&length);
    out.extend_from_slice(&crc);
    out.extend_from_slice(body);
    FRONT + body.len()
}

/// The length of the record of a [`Body::Commit`].
pub(super) const MARK: usize = FRONT + 1 + 8 + 1;

/// Whether `bytes`, as many as [`MARK`], are such a record.
pub(super) fn is_mark(bytes: &[u8]) -> bool {
    let Some((length, rest)) = bytes.split_first_chunk::<4>() else {
        return false;
    };
    let Some((crc, body)) = rest.split_first_chunk::<4>() else {
        return false;
    };
    body.first() == Some(&COMMIT)
        && usize::try_from(u32::from_be_bytes(*length)) == Ok(body.len())
        && crc32(&[length, body]).to_be_bytes() == *crc
}

/// What a record says, before its value has been looked into.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Body<'a> {
    Put { key: &'a [u8], value: &'a [u8] },
    Remove { key: &'a [u8] },
    Ended { client_id: &'a str },
    Commit { written: u64, stopped: bool },
}

impl<'a> Body<'a> {
    pub(super) fn encode(&self) -> Vec<u8> {
        match self {
            Body::Put { key, value } => {
                let length = u32::try_from(key.len()).unwrap_or(u32::MAX);
                [&[PUT], &length.to_be_bytes()[..], key, value].concat()
            }
            Body::Remove { key } => [&[REMOVE], *key].concat(),
            Body::Ended { client_id } => [&[ENDED], client_id.as_bytes()].concat(),
            Body::Commit { written, stopped } => {
                [&[COMMIT], &written.to_be_bytes()[..], &[u8::from(*stopped)]].concat()
            }
        }
    }

    /// `None` when there is no such record in this version.
    pub(super) fn decode(body: &'a [u8]) -> Option<Self> {
        let (&op, mut rest) = body.split_first()?;
        Some(match op {
            PUT => {
                let length = usize::try_from(get_u32(&mut rest).ok()?).ok()?;
                let (key, value) = rest.split_at_checked(length)?;
                Body::Put { key, value }
            }
            REMOVE => Body::Remove { key: rest },
            ENDED => Body::Ended {
                client_id: std::str::from_utf8(rest).ok()?,
            },
            COMMIT => {
                let (written, stopped) = rest.split_first_chunk()?;
                Body::Commit {
                    written: u64::from_be_bytes(*written),
                    stopped: match stopped {
                        [0] => false,
                        [1] => true,
                        _ => return None,
                    },
                }
            }
            _ => return None,
        })
    }

    /// The change it is; `None` for a [`Body::Commit`], and when it cannot be
    /// read.
    pub(super) fn change(&self) -> Option<Change> {
        match *self {
            Body::Put { key, value } => change(key, Some(value)),
            Body::Remove { key } => change(key, None),
            Body::Ended { client_id } => Some(Change::Ended {
                client_id: client_id.to_owned(),
            }),
            Body::Commit { .. } => None,
        }
    }
}

/// The key and the value of a change that is not [`Change::Ended`]; without a
/// value when there is none any more.
pub(super) fn key_and_value(change: &Change) -> Result<(Vec<u8>, Option<BytesMut>), Error> {
    let mut value = BytesMut::new();
    let out = &mut value;
    let (key, is_there) = match change {
        Change::Ended { client_id } => (client_key(SESSION, client_id), false),
        Change::Retained { topic, message } => {
            if let Some(kept) = message {
                // The key has the topic.
                put_date(kept.expires, out);
                put_u8(kept.message.qos as u8, out);
                put_content(&kept.message.properties, &kept.message.payload, out)?;
            }
            ([&[RETAINED], topic.as_bytes()].concat(), message.is_some())
        }
        Change::Will { client_id, will } => {
            if let Some(KeptWill { will, until }) = will {
                put_date(*until, out);
                put_u8(will.qos as u8 | u8::from(will.retain) << 2, out);
                put_string(&will.topic, out)?;
                put_content(&will.properties, &will.payload, out)?;
            }
            ([&[WILL], client_id.as_bytes()].concat(), will.is_some())
        }
        Change::Session { client_id, session } => {
            put_session(session, out)?;
            (client_key(SESSION, client_id), true)
        }
        Change::Progress {
            client_id,
            progress,
        } => {
            put_progress(progress, out);
            (client_key(PROGRESS, client_id), true)
        }
        Change::Message {
            client_id,
            number,
            message,
        } => {
            if let Some(kept) = message {
                put_date(kept.expires, out);
                put_u8(
                    kept.message.qos as u8 | u8::from(kept.message.retain) << 2,
                    out,
                );
                put_string(&kept.message.topic, out)?;
                put_content(&kept.message.properties, &kept.message.payload, out)?;
            }
            let mut key = client_key(MESSAGE, client_id);
            key.extend_from_slice(&number.to_be_bytes());
            (key, message.is_some())
        }
    };
    Ok((key, is_there.then_some(value)))
}

/// How the keys of the session of `client_id` begin.
pub(super) fn session_keys(client_id: &str) -> [Vec<u8>; 3] {
    [SESSION, PROGRESS, MESSAGE].map(|kind| client_key(kind, client_id))
}

/// The client whose session `key` stands for, if it is the key of one.
pub(super) fn session_of(key: &[u8]) -> Option<String> {
    let (&kind, mut key) = key.split_first()?;
    let client_id = (kind == SESSION).then(|| get_string(&mut key));
    client_id?.ok()
}

fn client_key(kind: u8, client_id: &str) -> Vec<u8> {
    // No longer than a string of MQTT is.
    let length = u16::try_from(client_id.len()).unwrap_or(u16::MAX);
    [&[kind], &length.to_be_bytes()[..], client_id.as_bytes()].concat()
}

/// Read a change from its key and its value.
fn change(key: &[u8], value: Option<&[u8]>) -> Option<Change> {
    let (&kind, mut key) = key.split_first()?;
    if matches!(kind, RETAINED | WILL) {
        let name = std::str::from_utf8(key).ok()?.to_owned();
        return Some(if kind == RETAINED {
            let message = value.map(|value| get_retained(&name, value));
            Change::Retained {
                topic: name,
                message: message.transpose().ok()?,
            }
        } else {
            Change::Will {
                client_id: name,
                will: value.map(get_will).transpose().ok()?,
            }
        });
    }
    let client_id = get_string(&mut key).ok()?;
    match (kind, value) {
        (SESSION, Some(value)) => Some(Change::Session {
            client_id,
            session: get_session(value).ok()?,
        }),
        (PROGRESS, Some(value)) => Some(Change::Progress {
            client_id,
            progress: get_progress(value).ok()?,
        }),
        (MESSAGE, value) => Some(Change::Message {
            client_id,
            number: u64::from_be_bytes(key.try_into().ok()?),
            message: value.map(get_message).transpose().ok()?,
        }),
        _ => None,
    }
}

// ---- the values ----------------------------------------------------------------

/// A moment by the calendar, or that there is none.
fn put_date(date: Option<u64>, out: &mut BytesMut) {
    put_u8(u8::from(date.is_some()), out);
    if let Some(date) = date {
        out.put_u64(date);
    }
}

fn get_date(buf: &mut &[u8]) -> Result<Option<u64>, Error> {
    if get_u8(buf)? == 0 {
        return Ok(None);
    }
    get_u64(buf).map(Some)
}

fn get_u64(buf: &mut &[u8]) -> Result<u64, Error> {
    Ok(u64::from(get_u32(buf)?) << 32 | u64::from(get_u32(buf)?))
}

/// `QoS` in the two low bits, and whether the one above is set.
fn get_flags(buf: &mut &[u8]) -> Result<(QoS, bool), Error> {
    let flags = get_u8(buf)?;
    let qos = match flags & 0b11 {
        0 => QoS::AtMostOnce,
        1 => QoS::AtLeastOnce,
        2 => QoS::ExactlyOnce,
        other => return Err(Error::BadQoS(other)),
    };
    Ok((qos, flags & 0b100 != 0))
}

/// Properties, and the payload up to the end.
fn put_content(
    properties: &[crate::v5::property::Property],
    payload: &Bytes,
    out: &mut BytesMut,
) -> Result<(), Error> {
    encode_properties(properties, out)?;
    out.extend_from_slice(payload);
    Ok(())
}

/// How many properties there may be has been seen to when the message came.
fn get_content(
    block: PropertyBlock,
    mut buf: &[u8],
) -> Result<(Vec<crate::v5::property::Property>, Bytes), Error> {
    let properties = decode_properties_within(block, &mut buf, usize::MAX)?;
    Ok((properties, Bytes::copy_from_slice(buf)))
}

fn get_retained(topic: &str, mut buf: &[u8]) -> Result<KeptMessage, Error> {
    let expires = get_date(&mut buf)?;
    let (qos, _) = get_flags(&mut buf)?;
    kept_message(topic.to_owned(), qos, true, expires, buf)
}

fn get_message(mut buf: &[u8]) -> Result<KeptMessage, Error> {
    let expires = get_date(&mut buf)?;
    let (qos, retain) = get_flags(&mut buf)?;
    let topic = get_string(&mut buf)?;
    kept_message(topic, qos, retain, expires, buf)
}

fn kept_message(
    topic: String,
    qos: QoS,
    retain: bool,
    expires: Option<u64>,
    content: &[u8],
) -> Result<KeptMessage, Error> {
    let (properties, payload) = get_content(PropertyBlock::Publish, content)?;
    Ok(KeptMessage {
        message: PublishV5 {
            topic,
            qos,
            retain,
            dup: false,
            packet_id: None,
            properties,
            payload,
        },
        expires,
    })
}

fn get_will(mut buf: &[u8]) -> Result<KeptWill, Error> {
    let until = get_date(&mut buf)?;
    let (qos, retain) = get_flags(&mut buf)?;
    let topic = get_string(&mut buf)?;
    let (properties, payload) = get_content(PropertyBlock::Will, buf)?;
    Ok(KeptWill {
        will: Will {
            topic,
            payload,
            qos,
            retain,
            properties,
        },
        until,
    })
}

fn put_session(session: &KeptSession, out: &mut BytesMut) -> Result<(), Error> {
    put_u32(session.expiry_secs, out);
    put_u8(u8::from(session.username.is_some()), out);
    if let Some(username) = &session.username {
        put_string(username, out)?;
    }
    for sub in &session.subscriptions {
        put_string(&sub.topic_filter, out)?;
        // As in a SUBSCRIBE (§3.8.3.1).
        let options = sub.qos as u8
            | u8::from(sub.no_local) << 2
            | u8::from(sub.retain_as_published) << 3
            | (sub.retain_handling as u8) << 4;
        put_u8(options, out);
    }
    Ok(())
}

fn get_session(mut buf: &[u8]) -> Result<KeptSession, Error> {
    let expiry_secs = get_u32(&mut buf)?;
    let has_name = get_u8(&mut buf)? != 0;
    let username = has_name.then(|| get_string(&mut buf)).transpose()?;
    let mut subscriptions = Vec::new();
    while buf.has_remaining() {
        let topic_filter = get_string(&mut buf)?;
        let options = buf.first().copied().unwrap_or_default();
        let (qos, no_local) = get_flags(&mut buf)?;
        subscriptions.push(SubscriptionV5 {
            topic_filter,
            qos,
            no_local,
            retain_as_published: options & 0b1000 != 0,
            retain_handling: RetainHandling::from_u8(options >> 4)
                .ok_or(Error::Malformed("no such Retain Handling"))?,
        });
    }
    Ok(KeptSession {
        username,
        expiry_secs,
        subscriptions,
    })
}

fn put_progress(progress: &KeptProgress, out: &mut BytesMut) {
    put_u8(u8::from(progress.leave.is_some()), out);
    if let Some(leave) = progress.leave {
        out.put_u64(leave.number);
        put_date(leave.end, out);
    }
    put_u16(progress.last_id, out);
    // There are no more than there are packet identifiers.
    let count = |length: usize| u32::try_from(length).unwrap_or(u32::MAX);
    put_u32(count(progress.under_way.len()), out);
    for &(number, packet_id) in &progress.under_way {
        out.put_u64(number);
        put_u16(packet_id, out);
    }
    for list in [&progress.released, &progress.received] {
        put_u32(count(list.len()), out);
        for &packet_id in list {
            put_u16(packet_id, out);
        }
    }
}

fn get_progress(mut buf: &[u8]) -> Result<KeptProgress, Error> {
    let buf = &mut buf;
    let is_away = get_u8(buf)? != 0;
    let leave = is_away
        .then(|| {
            Ok::<_, Error>(KeptLeave {
                number: get_u64(buf)?,
                end: get_date(buf)?,
            })
        })
        .transpose()?;
    let last_id = get_u16(buf)?;
    let under_way = (0..get_u32(buf)?)
        .map(|_| Ok((get_u64(buf)?, get_u16(buf)?)))
        .collect::<Result<_, Error>>()?;
    let mut list = || {
        let count = get_u32(buf)?;
        (0..count).map(|_| get_u16(buf)).collect::<Result<_, _>>()
    };
    Ok(KeptProgress {
        leave,
        last_id,
        under_way,
        released: list()?,
        received: list()?,
    })
}

#[cfg(test)]
mod tests {
    use super::{Body, FRONT, HEAD, VERSION, crc32, head, head_of, put_record, version_in};

    /// The check value of CRC-32/ISO-HDLC in the catalogue of parametrised CRC
    /// algorithms, <https://reveng.sourceforge.io/crc-catalogue/>.
    #[test]
    fn the_checksum_is_the_usual_one() {
        assert_eq!(crc32(&[b"123456789"]), 0xcbf4_3926);
        assert_eq!(crc32(&[b"1234", b"", b"56789"]), 0xcbf4_3926);
        assert_eq!(crc32(&[]), 0);
    }

    /// The first file of this format, byte for byte: it has to be read for as
    /// long as there are homes that have one.
    #[test]
    fn the_first_bytes_of_a_file() {
        assert_eq!(head(), *b"cave-home mqtt\0\n\x00\x01\xde\x0c\xd1\xab");
        assert_eq!(version_in(&head()), Some(VERSION));
        assert_eq!(version_in(&head_of(700)), Some(700));
        assert_eq!(version_in(&[0; HEAD]), None);
        let mut out = Vec::new();
        let commit = Body::Commit {
            written: 0x0102,
            stopped: true,
        };
        assert_eq!(put_record(&commit.encode(), &mut out), FRONT + 10);
        assert_eq!(out[..4], [0, 0, 0, 10]);
        assert_eq!(out[FRONT..], [4, 0, 0, 0, 0, 0, 0, 1, 2, 1]);
    }

    /// Bytes that have their right checksum and are no record.
    #[test]
    fn what_is_no_record_is_not_taken_for_one() {
        for body in [
            &[][..],
            &[0],
            &[5, 1, 2],
            // A key that is longer than the record.
            &[1, 0, 0, 0, 9, 1],
            &[1, 0, 0],
            // Not UTF-8.
            &[3, 0xff],
            &[4, 0, 0, 0, 0, 0, 0, 0, 1],
            &[4, 0, 0, 0, 0, 0, 0, 0, 1, 2],
        ] {
            assert_eq!(Body::decode(body), None, "{body:?}");
        }
        for body in [
            Body::Put {
                key: &[3, 0, 9],
                value: b"",
            },
            Body::Remove { key: &[9] },
            Body::Put {
                key: b"\x01t",
                value: b"\x01",
            },
            Body::Put {
                key: b"\x04\x00\x01a",
                value: b"\x00\x00\x00\xff\xff\xff\xff",
            },
        ] {
            assert_eq!(body.change(), None, "{body:?}");
        }
    }
}

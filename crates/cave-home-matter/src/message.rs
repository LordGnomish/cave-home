// SPDX-License-Identifier: Apache-2.0
//! One message as it goes over the network (Matter core specification, 4.4 and
//! 4.7): a head that everybody can read, and a payload that is sealed as soon
//! as the two have a session.
//!
//! Messages to groups of devices and heads that are hidden are not here: a hub
//! talks to one device at a time.

use crate::crypto::{Key, Nonce, open, seal};
use crate::error::MatterError;

/// The longest message that fits into every network (4.4.4).
pub const LONGEST: usize = 1280;

const HAS_SOURCE: u8 = 1 << 2;
/// Who a message is for: nobody named, a member, a group.
const DESTINATION: u8 = 0x03;
const VERSION: u8 = 0xF0;
const IS_HIDDEN: u8 = 1 << 7;
const HAS_MORE: u8 = 1 << 5;
const SESSION_KIND: u8 = 0x03;

const FROM_INITIATOR: u8 = 1 << 0;
const HAS_ACK: u8 = 1 << 1;
const WANTS_ACK: u8 = 1 << 2;
const HAS_SECURED_MORE: u8 = 1 << 3;
const HAS_VENDOR: u8 = 1 << 4;

/// The head of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The number the receiver has given the session, 0 before there is one.
    pub session: u16,
    /// How many messages the sender has sent, from some number on.
    pub counter: u32,
    pub source: Option<u64>,
    pub destination: Option<u64>,
}

/// What a message is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    /// Whether its sender has begun the exchange.
    pub from_initiator: bool,
    /// Whether it is sent again until somebody says that it has arrived.
    pub wants_ack: bool,
    /// The counter of a message that has arrived.
    pub ack: Option<u32>,
    pub opcode: u8,
    pub exchange: u16,
    pub protocol: u16,
    pub body: Vec<u8>,
}

const fn no_message() -> MatterError {
    MatterError::InvalidMessageLength
}

/// Take `N` bytes from the beginning of `rest`.
fn take<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], MatterError> {
    let (taken, behind) = rest.split_first_chunk::<N>().ok_or_else(no_message)?;
    *rest = behind;
    Ok(*taken)
}

/// Pass over a part that begins with its length.
fn skip(rest: &mut &[u8]) -> Result<(), MatterError> {
    let length = usize::from(u16::from_le_bytes(take(rest)?));
    *rest = rest.get(length..).ok_or_else(no_message)?;
    Ok(())
}

impl Header {
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut flags = 0;
        if self.source.is_some() {
            flags |= HAS_SOURCE;
        }
        if self.destination.is_some() {
            flags |= 1;
        }
        let mut bytes = vec![flags];
        bytes.extend(self.session.to_le_bytes());
        // To one member, nothing hidden, no extensions.
        bytes.push(0);
        bytes.extend(self.counter.to_le_bytes());
        for node in [self.source, self.destination].into_iter().flatten() {
            bytes.extend(node.to_le_bytes());
        }
        bytes
    }

    /// The head of the message in `bytes`, and what comes behind it.
    ///
    /// # Errors
    /// It is no message, or one of a kind that is not for a hub.
    pub fn from_bytes(bytes: &[u8]) -> Result<(Self, &[u8]), MatterError> {
        let mut rest = bytes;
        let [flags] = take(&mut rest)?;
        let session = u16::from_le_bytes(take(&mut rest)?);
        let [security] = take(&mut rest)?;
        let counter = u32::from_le_bytes(take(&mut rest)?);
        let is_for_one = flags & DESTINATION <= 1 && security & SESSION_KIND == 0;
        if flags & VERSION != 0 || security & IS_HIDDEN != 0 || !is_for_one {
            return Err(MatterError::Transport("a message of another kind".into()));
        }
        let mut node = |is_there: bool| -> Result<Option<u64>, MatterError> {
            is_there
                .then(|| take(&mut rest).map(u64::from_le_bytes))
                .transpose()
        };
        let source = node(flags & HAS_SOURCE != 0)?;
        let destination = node(flags & DESTINATION != 0)?;
        if security & HAS_MORE != 0 {
            skip(&mut rest)?;
        }
        let header = Self {
            session,
            counter,
            source,
            destination,
        };
        Ok((header, rest))
    }
}

impl Payload {
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut flags = 0;
        for (is_set, flag) in [
            (self.from_initiator, FROM_INITIATOR),
            (self.ack.is_some(), HAS_ACK),
            (self.wants_ack, WANTS_ACK),
        ] {
            if is_set {
                flags |= flag;
            }
        }
        let mut bytes = vec![flags, self.opcode];
        bytes.extend(self.exchange.to_le_bytes());
        bytes.extend(self.protocol.to_le_bytes());
        bytes.extend(self.ack.iter().flat_map(|counter| counter.to_le_bytes()));
        bytes.extend(&self.body);
        bytes
    }

    /// # Errors
    /// `bytes` is no payload, or one of a protocol that is not Matter's.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MatterError> {
        let mut rest = bytes;
        let [flags, opcode] = take(&mut rest)?;
        let exchange = u16::from_le_bytes(take(&mut rest)?);
        let protocol = u16::from_le_bytes(take(&mut rest)?);
        if flags & HAS_VENDOR != 0 && take::<2>(&mut rest)? != [0, 0] {
            return Err(MatterError::Transport("a maker's own protocol".into()));
        }
        let ack = if flags & HAS_ACK == 0 {
            None
        } else {
            Some(u32::from_le_bytes(take(&mut rest)?))
        };
        if flags & HAS_SECURED_MORE != 0 {
            skip(&mut rest)?;
        }
        Ok(Self {
            from_initiator: flags & FROM_INITIATOR != 0,
            wants_ack: flags & WANTS_ACK != 0,
            ack,
            opcode,
            exchange,
            protocol,
            body: rest.to_vec(),
        })
    }
}

/// What makes the seal of each message another one (4.8.1.1).
fn nonce(counter: u32, sender: u64) -> Nonce {
    let mut nonce = [0; 13];
    let (head, node) = nonce.split_at_mut(5);
    // The first byte is that of the head about security, which is 0 here.
    head[1..].copy_from_slice(&counter.to_le_bytes());
    node.copy_from_slice(&sender.to_le_bytes());
    nonce
}

/// The bytes of a message in a session. `sender` is the member that sends it,
/// or 0 before the device is one.
///
/// # Errors
/// It is too long to be sealed.
pub fn seal_message(
    header: &Header,
    payload: &Payload,
    key: &Key,
    sender: u64,
) -> Result<Vec<u8>, MatterError> {
    let mut bytes = header.to_bytes();
    let nonce = nonce(header.counter, sender);
    let sealed = seal(key, &nonce, &bytes, &payload.to_bytes())?;
    bytes.extend(sealed);
    Ok(bytes)
}

/// The payload of the message `bytes`, whose first `head` bytes are `header`.
///
/// # Errors
/// It is not from `sender`, not for whoever has `key`, or was changed.
pub fn open_message(
    bytes: &[u8],
    head: usize,
    header: &Header,
    key: &Key,
    sender: u64,
) -> Result<Payload, MatterError> {
    let (known, sealed) = bytes.split_at_checked(head).ok_or_else(no_message)?;
    // A head that says more about security than what is written here cannot be
    // opened, because the byte is a part of the nonce.
    let mut nonce = nonce(header.counter, sender);
    nonce[0] = known.get(3).copied().unwrap_or_default();
    Payload::from_bytes(&open(key, &nonce, known, sealed)?)
}

/// Which messages of one sender have been taken already (4.6.5).
#[derive(Debug, Clone, Default)]
pub struct Window {
    /// The highest counter so far, and which of the 32 below it were there.
    seen: Option<(u32, u32)>,
    /// Whether the count may go back: there is no key, so nothing is lost with
    /// a message that comes twice, and a device that has started again would
    /// not be heard.
    may_restart: bool,
}

impl Window {
    /// For messages without a session.
    #[must_use]
    pub const fn open() -> Self {
        Self {
            seen: None,
            may_restart: true,
        }
    }

    /// Whether the message `counter` is a new one. From then on it is not.
    pub fn takes(&mut self, counter: u32) -> bool {
        let Some((highest, below)) = self.seen else {
            self.seen = Some((counter, u32::MAX));
            // Those below were not seen, but nobody knows whether they are old.
            if !self.may_restart {
                self.seen = Some((counter, 0));
            }
            return true;
        };
        if counter > highest {
            let step = counter - highest;
            // The one that was the highest is the first below the new one.
            let below =
                below.checked_shl(step).unwrap_or(0) | 1_u32.checked_shl(step - 1).unwrap_or(0);
            self.seen = Some((counter, below));
            return true;
        }
        let back = highest - counter;
        if back == 0 {
            return false;
        }
        let Some(bit) = 1_u32.checked_shl(back - 1) else {
            if self.may_restart {
                self.seen = Some((counter, u32::MAX));
            }
            return self.may_restart;
        };
        if below & bit != 0 {
            return false;
        }
        self.seen = Some((highest, below | bit));
        true
    }
}

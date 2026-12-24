// SPDX-License-Identifier: Apache-2.0
//! cEMI: how a KNX interface wraps the telegrams of the bus.
//!
//! ```text
//!   byte 0     what it is: a request, an indication, a confirmation
//!   byte 1     n, how many bytes of additional information follow
//!   n bytes    additional information, of no use here
//!   2 bytes    control: standard frame, repeat, priority, hops, kind of destination
//!   2 bytes    the device that speaks
//!   2 bytes    the group, or one device
//!   1 byte     length of the rest without its first byte
//!   the rest   the service and its value (see [`crate::telegram`])
//! ```
//!
//! The home speaks to groups and listens to groups. Everything else that is
//! told on a bus is [`Heard::Other`]: it is not broken, and nobody has to hear
//! of it. The layout is that of the public KNX specification (3/6/3, EMI) and
//! of xknx (`xknx/cemi/`, MIT).

use crate::address::{GroupAddress, IndividualAddress};
use crate::error::{KnxError, Result};
use crate::telegram::GroupTelegram;

/// Standard frame, not repeated, not a system broadcast, low priority.
const CONTROL: u8 = 0xBC;
/// In the first control byte: the frame could not be sent.
const FAILED: u8 = 0x01;
/// In the second control byte: the destination is a group.
const TO_A_GROUP: u8 = 0x80;
/// In the second control byte: the addresses mean something else than usual.
const OTHER_FORMAT: u8 = 0x0F;
/// The second control byte: a group, over up to six couplers.
const CONTROL_OF_GROUP: u8 = 0xE0;
/// The service of KNX Data Secure, in ten bits.
const SECURE_SERVICE: u16 = 0x3F1;

/// What a cEMI frame with a telegram in it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    /// `L_Data.req`: the hub wants this on the bus.
    Request,
    /// `L_Data.ind`: this was on the bus.
    Indication,
    /// `L_Data.con`: what the hub wanted was on the bus, or could not be sent.
    Confirmation,
}

/// A telegram for a group, as an interface passes it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cemi {
    pub message: Message,
    /// Of a confirmation: nothing on the bus has taken the telegram.
    pub failed: bool,
    pub telegram: GroupTelegram,
}

/// What an interface has said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Group(Cemi),
    /// A telegram for this group that only those can read who have its key.
    Secured(GroupAddress),
    /// Something that is none of the home's business.
    Other,
}

impl Message {
    const ALL: [Self; 3] = [Self::Request, Self::Indication, Self::Confirmation];

    const fn code(self) -> u8 {
        match self {
            Self::Request => 0x11,
            Self::Indication => 0x29,
            Self::Confirmation => 0x2E,
        }
    }
}

impl Cemi {
    #[must_use]
    pub const fn new(message: Message, telegram: GroupTelegram) -> Self {
        Self {
            message,
            failed: false,
            telegram,
        }
    }

    /// The bytes of the frame.
    ///
    /// # Errors
    /// The value of the telegram is longer than a telegram can be.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let rest = self.telegram.encode_apdu()?;
        let length = u8::try_from(rest.len() - 1)
            .map_err(|_| KnxError::Telegram("the value is too long".to_owned()))?;
        let control = CONTROL | if self.failed { FAILED } else { 0 };
        let mut frame = vec![self.message.code(), 0, control, CONTROL_OF_GROUP];
        frame.extend(self.telegram.source.to_bytes());
        frame.extend(self.telegram.destination.to_bytes());
        frame.push(length);
        frame.extend(rest);
        Ok(frame)
    }

    /// Read the bytes of a frame.
    ///
    /// # Errors
    /// The frame has a telegram in it and is broken.
    pub fn decode(frame: &[u8]) -> Result<Heard> {
        let broken = || KnxError::Telegram("the frame is too short or too long".to_owned());
        let (code, frame) = frame.split_first().ok_or_else(broken)?;
        let message = Message::ALL
            .into_iter()
            .find(|message| message.code() == *code);
        let Some(message) = message else {
            return Ok(Heard::Other);
        };
        let (more, frame) = frame.split_first().ok_or_else(broken)?;
        let frame = frame.get(usize::from(*more)..).ok_or_else(broken)?;
        let [first, second, s1, s2, d1, d2, length, rest @ ..] = frame else {
            return Err(broken());
        };
        let group = GroupAddress::from_bytes([*d1, *d2]);
        let is_to_a_group = second & TO_A_GROUP != 0 && second & OTHER_FORMAT == 0;
        if !is_to_a_group || group.raw() == 0 {
            return Ok(Heard::Other);
        }
        // The first byte of the rest is not counted.
        if rest.len() != usize::from(*length) + 1 {
            return Err(broken());
        }
        let [high, low, ..] = rest else {
            return Err(broken());
        };
        let service = u16::from_be_bytes([*high, *low]);
        if service == SECURE_SERVICE {
            return Ok(Heard::Secured(group));
        }
        // Reading, answering and writing a value are the services 0 to 2. The six
        // bits above are those of the transport layer, and none is set for a
        // plain group.
        if service >> 6 > 2 {
            return Ok(Heard::Other);
        }
        let source = IndividualAddress::from_bytes([*s1, *s2]);
        Ok(Heard::Group(Self {
            message,
            failed: first & FAILED != 0,
            telegram: GroupTelegram::decode_apdu(source, group, rest)?,
        }))
    }
}

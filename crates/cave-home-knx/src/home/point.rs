// SPDX-License-Identifier: Apache-2.0
//! One value of a thing: where the hub sets it, and where it hears of it.
//!
//! - With a group for the state, only what is told there is the state. What
//!   somebody says to the thing, the hub or a switch at the wall, changes
//!   nothing yet: the thing is to tell what it has made of it, and is asked if it
//!   does not.
//! - Without one, what is said to the thing on the bus is all there is to know.

use crate::installation::{Groups, Sync};
use crate::telegram::{GroupTelegram, Payload};
use crate::{GroupAddress, GroupService};

/// A telegram the hub is to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Say {
    pub to: GroupAddress,
    pub service: GroupService,
    pub value: Payload,
    pub content: Content,
    /// What counts is when it is said: it does not wait behind what others want,
    /// and is said again if it does not get through.
    pub is_urgent: bool,
}

/// What a telegram says to its group. While two of them wait, only the newer one
/// may be needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    /// The whole value.
    Whole,
    /// The way of a blind to this place, which is no end.
    Way(u8),
    /// The color alone, for a lamp that takes it together with its brightness,
    /// or the brightness alone.
    Color,
    Brightness,
    /// A blind is to stop.
    Stop,
    /// A step or a scene: two are not one.
    Each,
}

impl Content {
    /// Whether nobody needs an `older` one any more.
    pub const fn replaces(self, older: Self) -> bool {
        matches!(
            (self, older),
            (Self::Whole, Self::Whole | Self::Color | Self::Brightness)
                | (Self::Whole | Self::Way(_), Self::Way(_))
                | (Self::Way(_), Self::Whole)
                | (Self::Color, Self::Color)
                | (Self::Brightness, Self::Brightness)
                | (Self::Stop, Self::Stop)
        )
    }
}

impl Say {
    pub const fn write(to: GroupAddress, value: Payload) -> Self {
        Self {
            to,
            service: GroupService::Write,
            value,
            content: Content::Whole,
            is_urgent: false,
        }
    }

    /// The same for something that is not a value.
    pub fn some(content: Content, to: GroupAddress, value: Payload) -> Self {
        Self {
            content,
            ..Self::write(to, value)
        }
    }

    #[must_use]
    pub fn urgent_if(self, is_urgent: bool) -> Self {
        Self { is_urgent, ..self }
    }

    /// Ask for the value of `to`.
    pub fn question(to: GroupAddress) -> Self {
        Self {
            service: GroupService::Read,
            ..Self::write(to, Payload::None)
        }
    }
}

/// What a telegram means for a thing.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Heard {
    /// Something has been told, new or not.
    pub is_news: bool,
    /// Groups that should tell something soon.
    pub check: Vec<GroupAddress>,
    /// The value is of another kind than the file says.
    pub is_unfit: bool,
    pub say: Vec<Say>,
}

impl Heard {
    pub fn and(mut self, other: Self) -> Self {
        self.is_news |= other.is_news;
        self.is_unfit |= other.is_unfit;
        self.check.extend(other.check);
        self.say.extend(other.say);
        self
    }

    pub const fn news(&self) -> bool {
        self.is_news
    }
}

/// See the [module](self).
#[derive(Debug)]
pub struct Point<T> {
    /// Where it is set.
    to: Groups,
    /// Where it is told.
    from: Groups,
    read: fn(&Payload) -> Option<T>,
    pub value: Option<T>,
}

impl<T> Point<T> {
    pub const fn new(to: Groups, from: Groups, read: fn(&Payload) -> Option<T>) -> Self {
        Self {
            to,
            from,
            read,
            value: None,
        }
    }

    /// One that is only heard.
    pub fn heard(from: Groups, read: fn(&Payload) -> Option<T>) -> Self {
        Self::new(Groups::default(), from, read)
    }

    /// Where the hub can set it.
    pub fn target(&self) -> Option<GroupAddress> {
        self.to.first()
    }

    /// Where the hub can ask for it.
    pub fn state(&self) -> Option<GroupAddress> {
        self.from.first()
    }

    /// Whether the file has any group for it.
    pub fn is_there(&self) -> bool {
        !(self.to.is_empty() && self.from.is_empty())
    }

    pub fn groups(&self) -> impl Iterator<Item = GroupAddress> + '_ {
        self.to.0.iter().chain(&self.from.0).copied()
    }

    pub fn question(&self, sync: Sync) -> Option<(GroupAddress, Sync)> {
        Some((self.state()?, sync))
    }

    pub fn hear(&mut self, telegram: &GroupTelegram) -> Heard {
        let mut heard = Heard::default();
        let is_state = self.from.has(telegram.destination);
        let is_command = self.to.has(telegram.destination);
        if telegram.service == GroupService::Read || !(is_state || is_command) {
            return heard;
        }
        if is_state || self.from.is_empty() {
            match (self.read)(&telegram.payload) {
                Some(value) => {
                    self.value = Some(value);
                    heard.is_news = true;
                }
                None => heard.is_unfit = true,
            }
        } else {
            heard.check.extend(self.state());
        }
        heard
    }
}

impl Groups {
    pub fn has(&self, address: GroupAddress) -> bool {
        self.0.iter().any(|group| group.raw() == address.raw())
    }
}

/// On or off, up or down: one bit.
pub fn bit(payload: &Payload) -> Option<bool> {
    match payload {
        Payload::Small(value) => crate::dpt::dpt1::decode(*value).ok(),
        _ => None,
    }
}

pub fn byte(payload: &Payload) -> Option<u8> {
    match payload {
        Payload::Bytes(bytes) => match bytes.as_slice() {
            [byte] => Some(*byte),
            _ => None,
        },
        _ => None,
    }
}

/// A part of a hundred, from 0 to 100.
pub fn percent(payload: &Payload) -> Option<u8> {
    let percent = crate::dpt::dpt5::decode_scaling(byte(payload)?);
    Some(percent.round_ties_even() as u8)
}

pub const fn say_bit(value: bool) -> Payload {
    Payload::Small(crate::dpt::dpt1::encode(value))
}

pub fn say_byte(value: u8) -> Payload {
    Payload::Bytes(vec![value])
}

pub fn say_percent(value: u8) -> Payload {
    say_byte((f64::from(value.min(100)) / 100.0 * 255.0).round_ties_even() as u8)
}

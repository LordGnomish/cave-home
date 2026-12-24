// SPDX-License-Identifier: Apache-2.0
//! The numbers of Nuki, for states, actions, doors and errors, as things.
//!
//! They are the same over MQTT and over the bridge. They are listed in Nuki's
//! documentation of the MQTT API 1.6 (section 3), of the Bridge HTTP API 1.13.3
//! (section 4) and, for the errors, of the Smart Lock API 2.3.1 and the Opener
//! API 1.1.0 (section 6); `SOURCES.md` has the addresses.

use std::fmt;

/// The number that is printed on a device, and that no other one has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NukiId(pub u32);

impl NukiId {
    /// The id in a topic: up to eight hexadecimal digits.
    pub fn from_hex(text: &str) -> Option<Self> {
        let is_hex = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_hexdigit());
        let number = u32::from_str_radix(text, 16).ok()?;
        (is_hex && number != 0).then_some(Self(number))
    }
}

/// As Home Assistant writes it (`parse_id`, `components/nuki/helpers.py`).
impl fmt::Display for NukiId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:X}", self.0)
    }
}

/// What a device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A lock on a door.
    Lock,
    /// The Opener, which presses the button of an intercom.
    Opener,
}

/// What is behind a device type, and what a person calls it. `None` for a type
/// that came after the documentation: nobody knows what its states mean.
pub const fn kind(device_type: u8) -> Option<(Kind, &'static str)> {
    match device_type {
        0 => Some((Kind::Lock, "Smart Lock")),
        2 => Some((Kind::Opener, "Opener")),
        3 => Some((Kind::Lock, "Smart Door")),
        4 => Some((Kind::Lock, "Smart Lock (3rd or 4th generation)")),
        5 => Some((Kind::Lock, "Smart Lock (5th generation)")),
        _ => None,
    }
}

/// The kind of device that a person calls `model`: the way back from [`kind`].
pub fn known_model(model: &str) -> Option<(Kind, &'static str)> {
    (0..=u8::MAX)
        .filter_map(kind)
        .find(|(_, known)| *known == model)
}

/// The mode of an Opener that opens whenever somebody rings.
pub const CONTINUOUS: u8 = 3;

/// The state of the home for the state `code` of a device. `None` if the device
/// itself does not know, or if nobody knows what it says.
///
/// A lock that is `unlatched` holds the latch back: the door is `open` in the
/// words of Home Assistant. An Opener is `unlocked` while a ring opens the door
/// (`NukiOpenerEntity.is_locked`, `components/nuki/lock.py`).
pub const fn state(kind: Kind, code: u8, mode: Option<u8>) -> Option<&'static str> {
    match (kind, code) {
        (Kind::Lock, 1) => Some("locked"),
        (Kind::Lock, 2) => Some("unlocking"),
        (Kind::Lock, 3 | 6) | (Kind::Opener, 3) => Some("unlocked"),
        (Kind::Lock, 4) => Some("locking"),
        (_, 5) => Some("open"),
        (_, 7) => Some("opening"),
        (Kind::Lock, 254) => Some("jammed"),
        (Kind::Opener, 1) => match mode {
            Some(CONTINUOUS) => Some("unlocked"),
            // It has to say that it is in no such mode.
            Some(_) => Some("locked"),
            None => None,
        },
        _ => None,
    }
}

/// What a sensor at the door says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    /// There is no sensor, or it is switched off.
    NoSensor,
    Closed,
    Open,
    /// The sensor does not know, is not set up or has been taken away.
    Unknown,
}

pub const fn door(code: u8) -> Door {
    match code {
        0 | 1 => Door::NoSensor,
        2 => Door::Closed,
        3 => Door::Open,
        _ => Door::Unknown,
    }
}

/// What a device can be told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Unlock,
    Lock,
    /// Pull the latch. At an Opener: open the door.
    Unlatch,
    /// Unlock, wait and lock again.
    LockNGo,
    LockNGoUnlatch,
    /// Lock with as many turns as the lock can do. Only somebody else asks for
    /// that.
    FullLock,
    /// Open whenever somebody rings, once.
    RingToOpen,
    RingToOpenOff,
    /// Open whenever somebody rings, for as long as it is switched on.
    Continuous,
    ContinuousOff,
}

impl Action {
    pub const fn code(self) -> u8 {
        match self {
            Self::Unlock | Self::RingToOpen => 1,
            Self::Lock | Self::RingToOpenOff => 2,
            Self::Unlatch => 3,
            Self::LockNGo | Self::Continuous => 4,
            Self::LockNGoUnlatch | Self::ContinuousOff => 5,
            Self::FullLock => 6,
        }
    }

    /// The action `code` of a device of this kind. `None` for a button or a
    /// fob that does nothing (80, 90), and for what nobody knows.
    pub const fn from_code(kind: Kind, code: u8) -> Option<Self> {
        match (kind, code) {
            (Kind::Lock, 1) => Some(Self::Unlock),
            (Kind::Lock, 2) => Some(Self::Lock),
            (_, 3) => Some(Self::Unlatch),
            (Kind::Lock, 4) => Some(Self::LockNGo),
            (Kind::Lock, 5) => Some(Self::LockNGoUnlatch),
            (Kind::Lock, 6) => Some(Self::FullLock),
            (Kind::Opener, 1) => Some(Self::RingToOpen),
            (Kind::Opener, 2) => Some(Self::RingToOpenOff),
            (Kind::Opener, 4) => Some(Self::Continuous),
            (Kind::Opener, 5) => Some(Self::ContinuousOff),
            _ => None,
        }
    }

    /// Its name in the attribute `last_action`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unlock => "unlock",
            Self::Lock => "lock",
            Self::Unlatch => "unlatch",
            Self::LockNGo => "lock_n_go",
            Self::LockNGoUnlatch => "lock_n_go_unlatch",
            Self::FullLock => "full_lock",
            Self::RingToOpen => "ring_to_open",
            Self::RingToOpenOff => "ring_to_open_off",
            Self::Continuous => "continuous_mode",
            Self::ContinuousOff => "continuous_mode_off",
        }
    }
}

/// Why a device has not done what it was told, by its error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Something is in the way of the bolt.
    Blocked,
    /// The lock tried, and its motor or its clutch has failed.
    Motor,
    /// It does something else at the moment.
    Busy,
    /// Somebody has pressed its button meanwhile.
    Canceled,
    NotCalibrated,
    /// It does not know where its bolt is.
    PositionUnknown,
    /// The batteries are too weak.
    WeakBatteries,
    NeedsUpdate,
    /// It does not let the home do that, or not at this hour.
    NotAllowed,
    /// Something else, with its number.
    Other(u8),
}

impl Fault {
    /// `None` for 0, which is no error.
    pub const fn from_code(kind: Kind, code: u8) -> Option<Self> {
        Some(match (kind, code) {
            (_, 0) => return None,
            (_, 0x20 | 0x25 | 0x26 | 0x27) => Self::NotAllowed,
            (Kind::Lock, 0x41) => Self::PositionUnknown,
            (Kind::Lock, 0x42) => Self::Blocked,
            (Kind::Lock, 0x43 | 0x44 | 0x4A | 0x4B) => Self::Motor,
            (_, 0x45) => Self::Busy,
            (_, 0x46) => Self::Canceled,
            (_, 0x47) => Self::NotCalibrated,
            (_, 0x49) | (Kind::Lock, 0x4C) => Self::WeakBatteries,
            (Kind::Lock, 0x4D) => Self::NeedsUpdate,
            (_, other) => Self::Other(other),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_locked_only_if_it_says_so() {
        for code in 0..=u8::MAX {
            let is_locked = state(Kind::Lock, code, Some(2)) == Some("locked");
            assert_eq!(is_locked, code == 1, "{code}");
        }
    }

    #[test]
    fn every_state_of_a_lock_has_its_word() {
        for (code, word) in [
            (0, None),
            (2, Some("unlocking")),
            (3, Some("unlocked")),
            (4, Some("locking")),
            (5, Some("open")),
            (6, Some("unlocked")),
            (7, Some("opening")),
            (252, None),
            (253, None),
            (254, Some("jammed")),
            (255, None),
        ] {
            assert_eq!(state(Kind::Lock, code, None), word, "{code}");
        }
    }

    #[test]
    fn an_opener_that_opens_for_everybody_is_not_locked() {
        for (code, mode, word) in [
            (1, Some(2), Some("locked")),
            (1, Some(CONTINUOUS), Some("unlocked")),
            (1, None, None),
            (3, Some(2), Some("unlocked")),
            (5, Some(2), Some("open")),
            (7, Some(2), Some("opening")),
            (0, Some(2), None),
            (2, Some(2), None),
            (253, Some(2), None),
            (254, Some(2), None),
        ] {
            assert_eq!(state(Kind::Opener, code, mode), word, "{code} {mode:?}");
        }
    }

    #[test]
    fn a_door_is_closed_only_if_its_sensor_says_so() {
        for code in 0..=u8::MAX {
            let expected = match code {
                0 | 1 => Door::NoSensor,
                2 => Door::Closed,
                3 => Door::Open,
                _ => Door::Unknown,
            };
            assert_eq!(door(code), expected, "{code}");
        }
    }

    #[test]
    fn every_type_of_device_that_is_known_has_a_kind() {
        let kinds = (0..=u8::MAX).filter_map(|code| Some((code, kind(code)?.0)));
        let expected = [
            (0, Kind::Lock),
            (2, Kind::Opener),
            (3, Kind::Lock),
            (4, Kind::Lock),
            (5, Kind::Lock),
        ];
        assert!(kinds.eq(expected));
    }

    #[test]
    fn an_action_has_the_number_of_its_kind_of_device() {
        for (kind, codes) in [(Kind::Lock, 1..=6), (Kind::Opener, 1..=5)] {
            let known = (0..=u8::MAX).filter(|code| Action::from_code(kind, *code).is_some());
            assert!(known.eq(codes), "{kind:?}");
        }
        for kind in [Kind::Lock, Kind::Opener] {
            for code in 0..=u8::MAX {
                if let Some(action) = Action::from_code(kind, code) {
                    assert_eq!(action.code(), code, "{kind:?}");
                }
            }
        }
        assert_eq!(Action::from_code(Kind::Lock, 80), None);
        assert_eq!(Action::from_code(Kind::Opener, 90), None);
        assert_eq!(Action::from_code(Kind::Lock, 4), Some(Action::LockNGo));
        assert_eq!(Action::from_code(Kind::Opener, 4), Some(Action::Continuous));
    }

    #[test]
    fn only_0_is_no_error() {
        for kind in [Kind::Lock, Kind::Opener] {
            for code in 0..=u8::MAX {
                let is_fine = Fault::from_code(kind, code).is_none();
                assert_eq!(is_fine, code == 0, "{code}");
            }
        }
        for (code, fault) in [
            (0x27, Fault::NotAllowed),
            (0x41, Fault::PositionUnknown),
            (0x42, Fault::Blocked),
            (0x44, Fault::Motor),
            (0x45, Fault::Busy),
            (0x46, Fault::Canceled),
            (0x47, Fault::NotCalibrated),
            (0x49, Fault::WeakBatteries),
            (0x4D, Fault::NeedsUpdate),
            (0xFF, Fault::Other(255)),
        ] {
            assert_eq!(Fault::from_code(Kind::Lock, code), Some(fault), "{code:#x}");
        }
        // An Opener has no motor.
        let other = Fault::from_code(Kind::Opener, 0x42);
        assert_eq!(other, Some(Fault::Other(0x42)));
    }

    #[test]
    fn an_id_is_a_number_in_hexadecimal() {
        for text in ["2B00F1C4", "2b00f1c4"] {
            let id = NukiId::from_hex(text).map(|id| id.to_string());
            assert_eq!(id.as_deref(), Some("2B00F1C4"));
        }
        for text in ["", "0", "lock", "+1", "2B00F1C400"] {
            assert_eq!(NukiId::from_hex(text), None, "{text}");
        }
    }
}

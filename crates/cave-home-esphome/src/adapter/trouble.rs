// SPDX-License-Identifier: Apache-2.0
//! Why there is no connection to a device, in words for the household.

use super::mac::MacAddress;

/// Why a connection has not come about, or has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing at this address takes a connection.
    Unreachable,
    /// It has not answered in time.
    Silent,
    /// It has closed the connection without a word.
    Closed,
    /// It speaks to nobody without its key, and there is none.
    NeedsKey,
    /// It has another key.
    WrongKey,
    /// It has no key, and there is one for it. The home does not go on without
    /// it: whoever wrote the key down relies on it.
    HasNoKey,
    WrongPassword,
    /// It has no key, and the time in which it could be given one is over. It
    /// speaks to nobody until it starts again.
    TooLateForAKey,
    /// It has another name than the one that was written down.
    OtherName,
    /// It is another device than the one that was written down, which the home
    /// knows by this address.
    OtherDevice {
        known_as: MacAddress,
        now: MacAddress,
    },
    /// It is another device than the one that was at this address before.
    Replaced {
        before: MacAddress,
        now: MacAddress,
    },
    /// The settings name it at another address.
    Elsewhere,
    /// It had a key when it was reached at another address.
    KeyIsGone(MacAddress),
    /// It is known, and has another key than the one it was spoken to with. The
    /// home tries that one next.
    HasAnotherKey(MacAddress),
    /// The home reaches the same device at another address already.
    Twice,
    /// It does not say which device it is.
    Nameless,
    /// What is there does not speak this protocol.
    NoSuchDevice,
    /// It has said something that cannot be read.
    Garbled,
    /// One message is longer than any device sends.
    TooLong,
    /// It lists more things than there is room for.
    TooMany,
    TooOld,
    TooNew,
}

impl Trouble {
    /// Whether it lasts until a person has changed something. There is no
    /// hurry to try again then.
    pub const fn waits_for_somebody(self) -> bool {
        matches!(
            self,
            Self::NeedsKey
                | Self::WrongKey
                | Self::HasNoKey
                | Self::WrongPassword
                | Self::TooLateForAKey
                | Self::OtherName
                | Self::OtherDevice { .. }
                | Self::Replaced { .. }
                | Self::Elsewhere
                | Self::KeyIsGone(_)
                | Self::HasAnotherKey(_)
                | Self::Twice
                | Self::Nameless
                | Self::TooMany
                | Self::TooOld
                | Self::TooNew
        )
    }

    /// Whether it is about what the device has said, rather than about the
    /// network between the two.
    pub const fn is_of_the_device(self) -> bool {
        !matches!(self, Self::Unreachable | Self::Silent | Self::Closed)
    }

    /// What the log says about the device at `host`: what is the matter, and
    /// what to do.
    pub fn sentence(self, host: &str) -> String {
        let what = match self {
            Self::Unreachable => "cannot be reached; check that it has power and Wi-Fi",
            Self::Silent => "does not answer; check that it has power and Wi-Fi",
            Self::Closed => {
                "ends the connection as soon as it begins; check that your home has the right key \
                 for it, and that not too many others are connected to it"
            }
            Self::NeedsKey => {
                "only speaks to those who have its key; copy the key from the settings of the \
                 device"
            }
            Self::WrongKey => {
                "has another key than your home has for it; copy the key from the settings of the \
                 device once more"
            }
            Self::HasNoKey => {
                "has no key, but your home has one for it, so the two do not speak; give the \
                 device its key, or remove the one your home has"
            }
            Self::WrongPassword => {
                "has another password than your home has for it; copy the password from the \
                 settings of the device once more"
            }
            Self::TooLateForAKey => {
                "speaks to nobody any more, because it has no key and the time to give it one is \
                 over; give it a key in its settings, or take it off power for a moment"
            }
            Self::OtherName => {
                "has another name than the one you gave for it; check its address and its name"
            }
            Self::OtherDevice { known_as, now } => {
                return format!(
                    "the device at `{host}` has another MAC address than the one you gave for it, \
                     so your home leaves it alone; check its address; if you have replaced the \
                     device, write `mac: {now}` and `replaces: {known_as}` for it and start your \
                     home again"
                );
            }
            Self::Replaced { before, now } => {
                return format!(
                    "the device at `{host}` is another one than before, so your home leaves it \
                     alone; check the address of the device; if you have replaced it, write \
                     `mac: {now}` and `replaces: {before}` for it and start your home again; if it \
                     is a new one, write only the first"
                );
            }
            Self::Elsewhere => {
                "is one that you have given another address for, by its MAC address, so your home \
                 leaves it alone here; check the addresses of the two devices"
            }
            Self::KeyIsGone(mac) => {
                return format!(
                    "the device at `{host}` had a key when your home reached it at another \
                     address, and has none here, so your home leaves it alone; check the address \
                     and the key of the device; if it is the right one without a key, write `mac: \
                     {mac}` for it"
                );
            }
            Self::HasAnotherKey(_) => {
                "has another key than your home has for it; check the address of the device"
            }
            Self::Twice => {
                "is a device that your home reaches at another address already; one of the two is \
                 enough"
            }
            Self::Nameless => {
                "does not say which device it is, by its MAC address, so your home cannot show it"
            }
            Self::NoSuchDevice => "is no ESPHome device; check the address",
            Self::Garbled => "says something your home does not understand; restart the device",
            Self::TooLong => {
                "sends more at once than your home can take; restart the device, and update its \
                 software if that does not help"
            }
            Self::TooMany => "can do more things than your home has room for",
            Self::TooOld => "has software that is too old for your home; update it",
            Self::TooNew => {
                "has software that is newer than your home understands; update your home"
            }
        };
        format!("the device at `{host}` {what}")
    }
}

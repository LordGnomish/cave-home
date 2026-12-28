// SPDX-License-Identifier: Apache-2.0
//! The keys of a network.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{NoChance, chance};
use crate::wire::{mask_of, numbers_of};

/// A key of 128 bits. It has no text but that in the file of the network.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Key(pub(super) [u8; 16]);

impl Key {
    /// The key as it stands in the one command that hands it over.
    pub(crate) const fn in_command(&self) -> [u8; 16] {
        self.0
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let number = u128::from_be_bytes(self.0);
        serializer.collect_str(&format_args!("{number:032x}"))
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        // The text must not get into the error.
        if text.len() != 32 || !text.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(D::Error::custom("a key has 32 digits from 0 to f"));
        }
        u128::from_str_radix(&text, 16)
            .map(|number| Self(number.to_be_bytes()))
            .map_err(|_| D::Error::custom("a key has 32 digits from 0 to f"))
    }
}

/// What a device may have a key for. A higher one counts for more.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// Security 0: devices that do not know Security 2.
    Legacy,
    /// Nobody has looked which device it is.
    Unauthenticated,
    /// Somebody has compared the number on its label.
    Authenticated,
    /// The same, for what opens a house.
    AccessControl,
}

impl Class {
    /// All of them, from the highest on.
    pub const ALL: [Self; 4] = [
        Self::AccessControl,
        Self::Authenticated,
        Self::Unauthenticated,
        Self::Legacy,
    ];

    /// Its bit in a list of keys.
    const fn place(self) -> u8 {
        match self {
            Self::Unauthenticated => 0,
            Self::Authenticated => 1,
            Self::AccessControl => 2,
            Self::Legacy => 7,
        }
    }

    /// Whether a device gets the key only with the number on its label.
    #[must_use]
    pub const fn needs_number(self) -> bool {
        matches!(self, Self::Authenticated | Self::AccessControl)
    }

    /// The classes in a list of keys, from the highest on.
    #[must_use]
    pub fn in_mask(mask: u8) -> Vec<Self> {
        let places = numbers_of(&[mask], 0);
        Self::ALL
            .into_iter()
            .filter(|class| places.contains(&class.place()))
            .collect()
    }

    /// The list of keys with these classes.
    #[must_use]
    pub fn mask(classes: &[Self]) -> u8 {
        let places: Vec<u8> = classes.iter().map(|class| class.place()).collect();
        mask_of(&places, 0)[0]
    }
}

/// The keys of a network, one for each class.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Keys {
    access_control: Key,
    authenticated: Key,
    unauthenticated: Key,
    legacy: Key,
}

impl Keys {
    /// New ones, which nobody can guess.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn new() -> Result<Self, NoChance> {
        Ok(Self {
            access_control: Key(chance()?),
            authenticated: Key(chance()?),
            unauthenticated: Key(chance()?),
            legacy: Key(chance()?),
        })
    }

    /// The one for a class.
    #[must_use]
    pub const fn of(&self, class: Class) -> &Key {
        match class {
            Class::AccessControl => &self.access_control,
            Class::Authenticated => &self.authenticated,
            Class::Unauthenticated => &self.unauthenticated,
            Class::Legacy => &self.legacy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_no_text_but_that_in_its_file() -> Result<(), serde_json::Error> {
        let key = Key([0xa5; 16]);
        let keys = Keys {
            access_control: key,
            authenticated: key,
            unauthenticated: key,
            legacy: key,
        };
        let shown = format!("{keys:?} {keys:#?}").to_lowercase();
        assert!(!shown.contains("a5") && !shown.contains("165"), "{shown}");
        let text = serde_json::to_string(&keys)?;
        assert_eq!(text.matches(&"a5".repeat(16)).count(), 4);
        assert_eq!(serde_json::from_str::<Keys>(&text)?, keys);

        // Nor in the error about a key that is none.
        for wrong in [
            "a5".repeat(15),
            "g5".repeat(16),
            format!("+{}", "a5a".repeat(10) + "5"),
        ] {
            let text = text.replace(&"a5".repeat(16), &wrong);
            let error = serde_json::from_str::<Keys>(&text).err();
            let error = error.map(|error| error.to_string()).unwrap_or_default();
            assert!(error.contains("a key has 32 digits"), "{error}");
            assert!(!error.contains("5a5") && !error.contains("g5"), "{error}");
        }
        Ok(())
    }

    #[test]
    fn no_two_keys_are_the_same() -> Result<(), NoChance> {
        let (one, other) = (Keys::new()?, Keys::new()?);
        let mut keys: Vec<_> = [&one, &other]
            .into_iter()
            .flat_map(|keys| Class::ALL.map(|class| keys.of(class).0))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 8);
        Ok(())
    }

    #[test]
    fn a_list_of_keys_is_read_from_the_highest_on() {
        assert_eq!(Class::in_mask(0x87), Class::ALL);
        assert_eq!(Class::in_mask(0x78), []);
        assert_eq!(Class::mask(&Class::ALL), 0x87);
        assert_eq!(Class::mask(&[]), 0);
        assert!(Class::AccessControl > Class::Authenticated);
        assert!(Class::Unauthenticated > Class::Legacy);
        let with_number: Vec<_> = Class::ALL
            .into_iter()
            .filter(|class| class.needs_number())
            .collect();
        assert_eq!(with_number, [Class::AccessControl, Class::Authenticated]);
    }
}

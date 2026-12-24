// SPDX-License-Identifier: Apache-2.0
//! The address by which the network knows a device.

use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// The hardware address (MAC address) of a device.
///
/// A phone can have one of its own for each Wi-Fi, and that is the one the
/// console knows it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacAddress([u8; 6]);

/// The text is no such address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("this is not the address of a device: one looks like 00:00:5E:00:53:01")]
pub struct NoMacAddress;

impl FromStr for MacAddress {
    type Err = NoMacAddress;

    /// Twelve digits from 0 to F, in small letters or not, with `:` or `-`
    /// between the pairs or nothing: phones and computers show it in all of
    /// these ways.
    fn from_str(text: &str) -> Result<Self, NoMacAddress> {
        let digits: Vec<u8> = text
            .trim()
            .chars()
            .filter(|sign| !matches!(sign, ':' | '-'))
            .map(|sign| sign.to_digit(16).and_then(|digit| u8::try_from(digit).ok()))
            .collect::<Option<_>>()
            .ok_or(NoMacAddress)?;
        let digits: [u8; 12] = digits.try_into().map_err(|_| NoMacAddress)?;
        Ok(Self(std::array::from_fn(|at| {
            digits[2 * at] << 4 | digits[2 * at + 1]
        })))
    }
}

/// In small letters, with `:`, as the console writes it and Home Assistant has
/// it in the unique ids of such a device.
impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, byte) in self.0.iter().enumerate() {
            let sign = if at == 0 { "" } else { ":" };
            write!(f, "{sign}{byte:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{MacAddress, NoMacAddress};

    #[test]
    fn an_address_is_read_as_people_write_it() -> Result<(), NoMacAddress> {
        for text in ["00:00:5E:00:53:0a", "00005e00530A", " 00-00-5E-00-53-0A "] {
            assert_eq!(text.parse::<MacAddress>()?.to_string(), "00:00:5e:00:53:0a");
        }
        for text in [
            "",
            "nobody",
            "00:00:5E:00:53",
            "00:00:5E:00:53:0A:01",
            "00:00:5E:00:53:0G",
        ] {
            assert_eq!(text.parse::<MacAddress>(), Err(NoMacAddress), "{text}");
        }
        Ok(())
    }
}

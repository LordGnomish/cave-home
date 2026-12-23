// SPDX-License-Identifier: Apache-2.0
//! Who a device is.

use std::fmt;
use std::str::FromStr;

/// The MAC address of a device: who it is, whatever it is called and wherever
/// it is reached.
///
/// Of the things that tell devices apart in the documentation it is the only
/// one that is not a setting (ADR-036). Its text, `00:00:5E:00:53:01`, can be
/// stored, and read again with [`str::parse`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacAddress([u8; 6]);

/// A text that is not the MAC address of one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("this is not the address of a device")]
pub struct NotAnAddress;

impl FromStr for MacAddress {
    type Err = NotAnAddress;

    /// Six pairs of hexadecimal digits with colons in between, as in the
    /// answer to `Status 5`. The address of a group (RFC 9542 §2.1.1) and
    /// one of zeros only are nobody's.
    fn from_str(text: &str) -> Result<Self, NotAnAddress> {
        let mut octets = [0; 6];
        let mut parts = text.split(':');
        for octet in &mut octets {
            let part = parts.next().ok_or(NotAnAddress)?;
            if part.len() != 2 || !part.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                return Err(NotAnAddress);
            }
            *octet = u8::from_str_radix(part, 16).map_err(|_| NotAnAddress)?;
        }
        let is_a_group = octets[0] & 1 == 1;
        if parts.next().is_some() || is_a_group || octets == [0; 6] {
            return Err(NotAnAddress);
        }
        Ok(Self(octets))
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, octet) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(":")?;
            }
            write!(f, "{octet:02X}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

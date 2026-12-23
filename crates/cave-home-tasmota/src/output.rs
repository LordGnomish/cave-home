// SPDX-License-Identifier: Apache-2.0
//! The outputs of a device.

use std::fmt;

/// One of the outputs that a device switches: a relay, or its light.
///
/// They are numbered from 1, as in `Power<x>`. `Power` without a number is
/// the first one (documentation, Commands).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Output(u8);

impl Output {
    /// The only output of most devices.
    pub const FIRST: Self = Self(1);

    /// The highest number (documentation, Commands, `PulseTime<x>`).
    const LAST: Self = Self(32);

    /// The output `number`, `None` if no device has one with this number.
    #[must_use]
    pub const fn new(number: u8) -> Option<Self> {
        if number < Self::FIRST.0 || number > Self::LAST.0 {
            return None;
        }
        Some(Self(number))
    }

    /// Its number, from 1.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// The output that `name` is about when it is `what` with a number, or
    /// without one for the first: `POWER`, `POWER2`.
    pub(crate) fn in_name(name: &str, what: &str) -> Option<Self> {
        let number = name.strip_prefix(what)?;
        if number.is_empty() {
            return Some(Self::FIRST);
        }
        let is_plain = number.bytes().all(|digit| digit.is_ascii_digit());
        if !is_plain || number.starts_with('0') {
            return None;
        }
        Self::new(number.parse().ok()?)
    }
}

/// Its number.
impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

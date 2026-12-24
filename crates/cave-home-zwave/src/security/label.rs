// SPDX-License-Identifier: Apache-2.0
//! The label of a device, with 40 digits that no other device has.
//!
//! Often there is a square for the camera with the same digits in it. They are
//! the beginning of the public key of the device, so the home knows with them
//! that it speaks to this one.

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha1::{Digest as _, Sha1};

/// Why a text is no number of a label.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LabelError {
    /// There are more or fewer digits, or something else.
    #[error("the label has eight groups of five digits — enter them all, or the first five")]
    Digits,
    /// The first five digits are not five digits up to 65535.
    #[error("the number has five digits — enter the first five from the label")]
    Pin,
    /// The square was not read well.
    #[error("the square on the label was not read right — try it once more")]
    Square,
}

/// The first five digits of a label.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Pin(pub(super) u16);

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pin(…)")
    }
}

impl FromStr for Pin {
    type Err = LabelError;

    fn from_str(text: &str) -> Result<Self, LabelError> {
        group(text.trim()).map(Self).ok_or(LabelError::Pin)
    }
}

/// Five digits that fit into two octets.
fn group(text: &str) -> Option<u16> {
    let is_group = text.len() == 5 && text.bytes().all(|digit| digit.is_ascii_digit());
    text.parse().ok().filter(|_| is_group)
}

/// The number on a label.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub struct Label([u8; 16]);

impl fmt::Debug for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Label(…)")
    }
}

impl Label {
    /// Its first five digits.
    #[must_use]
    pub const fn pin(&self) -> Pin {
        Pin(u16::from_be_bytes([self.0[0], self.0[1]]))
    }

    pub(super) const fn octets(&self) -> &[u8; 16] {
        &self.0
    }

    /// The number a device shows that asks by itself to be let in, "NWI Home
    /// ID" …
    #[must_use]
    pub const fn asking(&self) -> [u8; 4] {
        let [.., a, b, c, d, _, _, _, _] = self.0;
        [a | 0xC0, b, c, d & 0xFE]
    }

    /// … and that by which the stick calls it then, "Auth Home ID".
    #[must_use]
    pub const fn answering(&self) -> [u8; 4] {
        let [.., a, b, c, d] = self.0;
        [a & 0x3F, b, c, d | 0x01]
    }

    /// Read what is in the square: "90", a version, a check value, the keys the
    /// device would like, the 40 digits, and what kind of product it is.
    fn from_square(text: &str) -> Result<Self, LabelError> {
        const CHECKED: usize = 9;
        const DIGITS: std::ops::Range<usize> = 12..52;
        let wrong = LabelError::Square;
        let check = text.get(4..CHECKED).and_then(group).ok_or(wrong)?;
        let checked = text.get(CHECKED..).ok_or(wrong)?;
        let digest = Sha1::digest(checked.as_bytes());
        if digest[..2] != check.to_be_bytes() {
            return Err(wrong);
        }
        Self::from_groups(text.get(DIGITS).ok_or(wrong)?).ok_or(wrong)
    }

    /// Read 40 digits.
    fn from_groups(digits: &str) -> Option<Self> {
        let mut octets = [0; 16];
        if digits.len() != 40 || !digits.is_ascii() {
            return None;
        }
        for (place, octets) in octets.chunks_mut(2).enumerate() {
            let number = group(digits.get(place * 5..place * 5 + 5)?)?;
            octets.copy_from_slice(&number.to_be_bytes());
        }
        Some(Self(octets))
    }
}

impl FromStr for Label {
    type Err = LabelError;

    /// The digits as they are printed, with anything or nothing between the
    /// groups, or the text in the square.
    fn from_str(text: &str) -> Result<Self, LabelError> {
        let text: String = text
            .trim()
            .trim_start_matches("zws2dsk:")
            .chars()
            .filter(|sign| !sign.is_whitespace() && *sign != '-')
            .collect();
        if text.starts_with("90") && text.len() > 40 {
            Self::from_square(&text)
        } else {
            Self::from_groups(&text).ok_or(LabelError::Digits)
        }
    }
}

/// The digits as they are printed: for the file of the network alone.
impl Serialize for Label {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let groups: Vec<String> = self
            .0
            .chunks(2)
            .map(|pair| format!("{:05}", u16::from_be_bytes([pair[0], pair[1]])))
            .collect();
        serializer.serialize_str(&groups.join("-"))
    }
}

impl<'de> Deserialize<'de> for Label {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Recorded, TestResult};
    use super::*;

    #[test]
    fn a_label_is_read_as_people_write_it() -> TestResult {
        let recorded = Recorded::read()?.label;
        let label: Label = recorded.digits.parse()?;
        assert_eq!(
            serde_json::to_string(&label)?,
            format!("{:?}", recorded.digits)
        );
        assert_eq!(label.asking().to_vec(), recorded.asking.0);
        assert_eq!(label.answering().to_vec(), recorded.joining.0);
        assert_eq!(label.pin(), recorded.digits[..5].parse()?);
        for text in [
            recorded.digits.replace('-', ""),
            recorded.digits.replace('-', " "),
            format!(" zws2dsk:{}\n", recorded.digits),
            recorded.smart.clone(),
            recorded.simple,
        ] {
            assert_eq!(text.parse(), Ok(label), "{text}");
        }
        assert_eq!(format!("{label:?} {:?}", label.pin()), "Label(…) Pin(…)");

        let damaged = recorded.smart.replacen("5699", "5698", 1);
        assert_ne!(damaged, recorded.smart);
        for (text, error) in [
            (&recorded.digits[..46], LabelError::Digits),
            (
                &recorded.digits.replace("56990", "65536"),
                LabelError::Digits,
            ),
            (
                &recorded.digits.replace("56990", "5699x"),
                LabelError::Digits,
            ),
            ("", LabelError::Digits),
            (&"ä".repeat(20), LabelError::Digits),
            (&damaged, LabelError::Square),
            (&recorded.smart[..41], LabelError::Square),
            (&format!("90{}", "ä".repeat(30)), LabelError::Square),
        ] {
            assert_eq!(text.parse::<Label>(), Err(error), "{text}");
        }
        for text in ["", "5699", "65536", "+5699", "056990"] {
            assert_eq!(text.parse::<Pin>(), Err(LabelError::Pin), "{text}");
        }
        assert_eq!(" 00042 ".parse(), Ok(Pin(42)));
        Ok(())
    }

    /// The bits by which the two numbers are told apart from that of a network.
    #[test]
    fn the_two_numbers_of_a_device_are_no_number_of_a_network() {
        assert_eq!(Label([0; 16]).asking(), [0xC0, 0, 0, 0]);
        assert_eq!(Label([0xFF; 16]).asking(), [0xFF, 0xFF, 0xFF, 0xFE]);
        assert_eq!(Label([0; 16]).answering(), [0, 0, 0, 1]);
        assert_eq!(Label([0xFF; 16]).answering(), [0x3F, 0xFF, 0xFF, 0xFF]);
    }
}

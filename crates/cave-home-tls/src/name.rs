// SPDX-License-Identifier: Apache-2.0
//! What a home is called in the address of its page.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// A name or an address, as a certificate has it and as somebody types it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Name {
    /// In small letters and without a dot at the end. In a certificate it may begin
    /// with `*.`, for any one word there.
    Word(String),
    Address(IpAddr),
}

/// It is neither a name nor an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoName;

impl fmt::Display for NoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("neither a name nor an address")
    }
}

impl std::error::Error for NoName {}

impl Name {
    /// Whether whoever asks for `asked` has found this one.
    #[must_use]
    pub fn covers(&self, asked: &Self) -> bool {
        let (Self::Word(own), Self::Word(asked)) = (self, asked) else {
            return self == asked;
        };
        own.strip_prefix("*.").map_or_else(
            || own == asked,
            |parent| {
                asked
                    .split_once('.')
                    .is_some_and(|(_, rest)| rest == parent)
            },
        )
    }
}

impl From<IpAddr> for Name {
    fn from(address: IpAddr) -> Self {
        Self::Address(address.to_canonical())
    }
}

impl FromStr for Name {
    type Err = NoName;

    /// Reads `hub.local`, `192.0.2.7`, `2001:db8::7` and `[2001:db8::7]`.
    fn from_str(text: &str) -> Result<Self, NoName> {
        let inside = text
            .strip_prefix('[')
            .and_then(|text| text.strip_suffix(']'));
        if let Ok(address) = inside.unwrap_or(text).parse::<IpAddr>() {
            return Ok(address.into());
        }
        let text = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
        let words = text.strip_prefix("*.").unwrap_or(&text);
        let is_word = |word: &str| {
            let is_letter = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
            (1..=63).contains(&word.len()) && word.bytes().all(is_letter)
        };
        // The last word of an address that is none is a number.
        let last = words.rsplit('.').next().unwrap_or_default();
        let is_number = last.bytes().all(|byte| byte.is_ascii_digit());
        let is_name = text.len() <= 253 && !is_number && words.split('.').all(is_word);
        is_name.then_some(Self::Word(text)).ok_or(NoName)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Word(name) => f.write_str(name),
            Self::Address(address) => address.fmt(f),
        }
    }
}

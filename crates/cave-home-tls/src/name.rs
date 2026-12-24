// SPDX-License-Identifier: Apache-2.0
//! What a home is called in the address of its page.

use crate::constraints::is_only_in_a_home;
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
    /// The one in the header `Host` of a request or in the address of a page, which
    /// can have a port behind it.
    ///
    /// # Errors
    /// There is none.
    pub fn before_the_port(host: &str) -> Result<Self, NoName> {
        let end = host.rfind(']').map_or(0, |end| end + 1);
        let port = host[end..].find(':').map_or(host.len(), |port| end + port);
        host[..port].parse()
    }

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

impl Name {
    pub(crate) const fn is_address(&self) -> bool {
        matches!(self, Self::Address(_))
    }

    /// Whether nobody in the internet can have a page under it: an address, one word
    /// (`hub`), or a name with an ending that is for homes (`hub.local`).
    #[must_use]
    pub fn is_only_in_a_home(&self) -> bool {
        match self {
            Self::Word(name) => is_only_in_a_home(name),
            Self::Address(_) => true,
        }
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

#[cfg(test)]
mod tests {
    use super::{Name, NoName};

    #[test]
    fn a_name_is_read_as_people_and_browsers_write_it() -> Result<(), NoName> {
        for (text, expected) in [
            ("hub.local", "hub.local"),
            ("HUB.Local.", "hub.local"),
            ("hub.local:8123", "hub.local"),
            ("192.0.2.7:8123", "192.0.2.7"),
            ("[2001:db8::7]:8123", "2001:db8::7"),
            ("[2001:db8::7]", "2001:db8::7"),
            ("[::ffff:192.0.2.7]:80", "192.0.2.7"),
            ("*.example.org", "*.example.org"),
            ("my_hub", "my_hub"),
        ] {
            assert_eq!(Name::before_the_port(text)?.to_string(), expected);
        }
        for text in [
            "",
            ":8123",
            "a b",
            "a..b",
            "hub.local/x",
            "1.2.3",
            "a@b",
            "[hub]",
            "\u{e4}.org",
        ] {
            assert_eq!(Name::before_the_port(text), Err(NoName), "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_star_stands_for_one_word() -> Result<(), NoName> {
        for (own, asked, expected) in [
            ("hub.example.org", "hub.example.org", true),
            ("*.example.org", "hub.example.org", true),
            ("*.example.org", "example.org", false),
            ("*.example.org", "a.hub.example.org", false),
            ("192.0.2.7", "192.0.2.7", true),
            ("192.0.2.7", "192.0.2.8", false),
        ] {
            let (own, asked): (Name, Name) = (own.parse()?, asked.parse()?);
            assert_eq!(own.covers(&asked), expected, "{own} {asked}");
        }
        Ok(())
    }

    #[test]
    fn some_names_nobody_in_the_internet_has() -> Result<(), NoName> {
        for (name, expected) in [
            ("hub", true),
            ("hub.local", true),
            ("hub.fritz.box", true),
            ("203.0.113.4", true),
            ("hub.example.org", false),
            ("hub.local.example.org", false),
            ("notlocal.org", false),
            ("hub.mylan", false),
        ] {
            assert_eq!(
                name.parse::<Name>()?.is_only_in_a_home(),
                expected,
                "{name}"
            );
        }
        Ok(())
    }
}

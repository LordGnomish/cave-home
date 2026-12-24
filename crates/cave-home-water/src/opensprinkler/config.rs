// SPDX-License-Identifier: Apache-2.0
//! The settings of the adapter.

use super::Language;
use hyper::http::uri::Authority;
use md5::{Digest, Md5};
use std::collections::BTreeMap;
use std::fmt::{self, Write};
use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;
use thiserror::Error;

/// The settings of the adapter.
#[derive(Debug, Clone, Default)]
pub struct OpenSprinklerConfig {
    pub controllers: Vec<ControllerSettings>,
    /// The language of the names that the home gives.
    pub language: Language,
    pub pace: Pace,
    /// The file that keeps how long a station runs when somebody opens it.
    /// Without it, that is forgotten with every restart.
    pub memory: Option<PathBuf>,
}

/// A controller the hub is told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerSettings {
    pub address: Address,
    /// `None` for a controller that is set to ask for none.
    pub password: Option<Password>,
    /// What the household calls the garden, instead of the name in the
    /// controller.
    pub name: Option<String>,
    /// What the household calls a station, by its number from 1 on, instead of
    /// the name in the controller.
    pub stations: BTreeMap<usize, String>,
    /// What the pulse rate in the controller counts. The controller has a number
    /// without a unit.
    pub volume: VolumeUnit,
}

impl ControllerSettings {
    #[must_use]
    pub const fn new(address: Address) -> Self {
        Self {
            address,
            password: None,
            name: None,
            stations: BTreeMap::new(),
            volume: VolumeUnit::Liters,
        }
    }
}

/// How water is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VolumeUnit {
    #[default]
    Liters,
    Gallons,
}

impl VolumeUnit {
    pub(super) const fn volume(self) -> &'static str {
        match self {
            Self::Liters => "L",
            Self::Gallons => "gal",
        }
    }

    pub(super) const fn flow(self) -> &'static str {
        match self {
            Self::Liters => "L/min",
            Self::Gallons => "gal/min",
        }
    }
}

/// Where a controller is in the network of the house: `192.0.2.30`, with `:8080`
/// behind it if it is not at the usual port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    host: String,
    port: u16,
}

/// The address is none.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not the address of a controller — write it like 192.0.2.30")]
pub struct NoAddress(String);

impl Address {
    /// The port of a controller that nobody has changed.
    pub const USUAL_PORT: u16 = 80;

    /// `host` at this `port`, whatever port stands in it.
    ///
    /// # Errors
    /// It is no host.
    pub fn new(host: &str, port: u16) -> Result<Self, NoAddress> {
        Ok(Self {
            port,
            ..host.parse()?
        })
    }

    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }
}

impl FromStr for Address {
    type Err = NoAddress;

    fn from_str(text: &str) -> Result<Self, NoAddress> {
        let read = || {
            let text = text.trim();
            let text = text.strip_prefix("http://").unwrap_or(text);
            let text = text.strip_suffix('/').unwrap_or(text);
            if text.parse::<Ipv6Addr>().is_ok() {
                return Some(Self {
                    host: text.to_ascii_lowercase(),
                    port: Self::USUAL_PORT,
                });
            }
            let place: Authority = text.parse().ok()?;
            // There may be a name before it, or a password: that is none.
            let port = match place.as_str().strip_prefix(place.host())? {
                "" => Self::USUAL_PORT,
                port => {
                    let port = port.strip_prefix(':')?.parse().ok();
                    port.filter(|port| *port > 0)?
                }
            };
            let host = place.host();
            let bare = host.strip_prefix('[').and_then(|one| one.strip_suffix(']'));
            let host = bare.unwrap_or(host).to_ascii_lowercase();
            (!host.is_empty()).then_some(Self { host, port })
        };
        read().ok_or_else(|| NoAddress(text.chars().take(100).collect()))
    }
}

/// Without the port if it is the usual one.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        if self.port == Self::USUAL_PORT {
            Ok(())
        } else {
            write!(f, ":{}", self.port)
        }
    }
}

/// The password of a controller, in the form in which it is sent. Whoever has
/// that can open every valve, so neither form is ever printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// `text`, as somebody types it.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut hash = String::new();
        for byte in Md5::digest(text.as_bytes()) {
            // Writing into a text does not fail.
            let _ = write!(hash, "{byte:02x}");
        }
        Self(hash)
    }

    pub(super) fn sent(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

/// How long the adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// For an answer, all of it.
    pub answer: Duration,
    /// From one look at what runs to the next.
    pub look: Duration,
    /// The same in the moments after a command.
    pub soon: Duration,
    /// From one look at the names, the programmes and the settings to the next.
    pub settings: Duration,
    /// Before the second try. Each pause is twice as long as the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
    /// Before a controller is tried again that somebody has to do something
    /// about: with another password, say.
    pub wrong_password: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(10),
            look: Duration::from_secs(5),
            soon: Duration::from_secs(1),
            settings: Duration::from_secs(60),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            wrong_password: Duration::from_secs(300),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_taken_as_a_person_writes_it() -> Result<(), NoAddress> {
        for (written, meant) in [
            ("192.0.2.30", "192.0.2.30"),
            (" http://192.0.2.30/ ", "192.0.2.30"),
            ("Garden.example.org:8080", "garden.example.org:8080"),
            ("2001:db8::30", "[2001:db8::30]"),
            ("[2001:db8::30]:81", "[2001:db8::30]:81"),
        ] {
            assert_eq!(written.parse::<Address>()?.to_string(), meant);
        }
        for none in [
            "",
            "a b",
            "me:secret@192.0.2.30",
            "192.0.2.30:0",
            "x:y",
            "a/b",
        ] {
            assert!(none.parse::<Address>().is_err(), "{none}");
        }
        assert_eq!(Address::new("192.0.2.30", 81)?.port(), 81);
        Ok(())
    }

    /// The documentation names this one.
    #[test]
    fn a_password_is_sent_as_its_md5_in_small_letters() {
        let sent = Password::new("sprinkler");
        assert_eq!(sent.sent(), "e0ff85143dfa717536cbb668cc8f8e8b");
    }
}

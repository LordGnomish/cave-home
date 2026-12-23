// SPDX-License-Identifier: Apache-2.0
//! Where a device is in the network of the house.

use hyper::http::uri::Authority;
use std::fmt;
use thiserror::Error;

/// Where a device is reached: a name or a number, `192.0.2.10` say, with
/// `:8080` behind it if it is not at the usual door.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    host: String,
    port: u16,
}

/// The address is none. The error names the place only.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not the address of a device in your home — write it like 192.0.2.10")]
pub struct NoAddress(String);

impl Address {
    /// Read what a person has written down or copied from the browser
    /// (`http://192.0.2.10/`). Without a number behind it the door is
    /// `usual_port`.
    ///
    /// # Errors
    /// It is no address, or one with a name and a password in it.
    pub fn read(text: &str, usual_port: u16) -> Result<Self, NoAddress> {
        let read = || {
            let text = text.trim();
            let text = text.strip_prefix("http://").unwrap_or(text);
            let text = text.strip_suffix('/').unwrap_or(text);
            let place: Authority = text.parse().ok()?;
            let port = match place.as_str().strip_prefix(place.host())? {
                "" => usual_port,
                port => port.strip_prefix(':')?.parse().ok()?,
            };
            let host = place.host();
            let bare = host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'));
            let host = bare.unwrap_or(host).to_ascii_lowercase();
            (port > 0 && !host.is_empty()).then_some(Self { host, port })
        };
        read().ok_or_else(|| {
            let place = text.rsplit('@').next().unwrap_or_default();
            NoAddress(place.chars().take(100).collect())
        })
    }

    /// The name or the number to connect to.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }
}

/// With the number of the door, always.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Address;

    #[test]
    fn what_a_person_writes_down_is_an_address() {
        let read = |text| Address::read(text, 80).map(|address| address.to_string());
        for (text, address) in [
            ("192.0.2.10", "192.0.2.10:80"),
            (" http://192.0.2.10/ ", "192.0.2.10:80"),
            ("Evcc.example.net:7070", "evcc.example.net:7070"),
            ("[2001:db8::1]:502", "[2001:db8::1]:502"),
        ] {
            assert_eq!(read(text).as_deref(), Ok(address));
        }
        for text in ["", "http://", "192.0.2.10:0", "192.0.2.10:x", "a b"] {
            assert!(read(text).is_err(), "{text}");
        }
        assert!(read("me:secret@192.0.2.10").is_err());
        assert!(read("192.0.2.10/page").is_err());
    }

    #[test]
    fn the_error_names_the_place_only() {
        for text in ["me:secret@192.0.2.10", "http://me:sec@ret@192.0.2.10/"] {
            let told = Address::read(text, 80).err().map(|error| error.to_string());
            let told = told.unwrap_or_default();
            assert!(told.contains("`192.0.2.10"), "{told}");
            assert!(!told.contains("me:"), "{told}");
            assert!(!told.contains("ret"), "{told}");
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Where a device is in the network of the house.

use hyper::http::uri::Authority;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use thiserror::Error;

/// Where a device is reached: a name or a number, `192.0.2.10` say, with
/// `:8080` behind it if it is not at the usual door.
///
/// What a person copies from the browser is taken as well:
/// `http://192.0.2.10/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    host: String,
    port: u16,
}

/// The address is none.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not the address of a Shelly device — write it like 192.0.2.10")]
pub struct NoAddress(String);

impl Address {
    /// The name or the number to connect to.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The same door at another number.
    pub(crate) fn moved_to(&self, host: IpAddr) -> Self {
        Self {
            host: host.to_string(),
            port: self.port,
        }
    }
}

impl FromStr for Address {
    type Err = NoAddress;

    fn from_str(text: &str) -> Result<Self, NoAddress> {
        let read = || {
            let text = text.trim();
            let text = text.strip_prefix("http://").unwrap_or(text);
            let text = text.strip_suffix('/').unwrap_or(text);
            let place: Authority = text.parse().ok()?;
            let port = match place.as_str().strip_prefix(place.host()) {
                Some("") => 80,
                Some(port) => port
                    .strip_prefix(':')?
                    .parse()
                    .ok()
                    .filter(|port| *port > 0)?,
                // There is a name before it, or a password.
                None => return None,
            };
            let host = place.host();
            let bare = host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'));
            let is_ipv6 = |bare: &str| bare.parse::<Ipv6Addr>().is_ok();
            let is_one = bare.map_or_else(|| is_a_host(host), is_ipv6);
            let host = bare.unwrap_or(host).to_ascii_lowercase();
            is_one.then_some(Self { host, port })
        };
        // What is before it may be a password.
        let named = || {
            text.rsplit_once('@')
                .map_or_else(|| text.to_owned(), |(_, place)| format!("…@{place}"))
        };
        read().ok_or_else(|| NoAddress(named().chars().take(100).collect()))
    }
}

/// Whether `host` is the number of a device or can be its name. What ends in a
/// number and is none is a slip: no name does.
fn is_a_host(host: &str) -> bool {
    let is_fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let end = host.trim_end_matches('.').rsplit('.').next();
    let is_number = end.is_some_and(|end| end.chars().all(|c| c.is_ascii_digit()));
    host.chars().all(is_fine) && (!is_number || host.parse::<Ipv4Addr>().is_ok())
}

/// As it is written: without the port if it is the usual one.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        if self.port == 80 {
            Ok(())
        } else {
            write!(f, ":{}", self.port)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_taken_as_a_person_writes_it() -> Result<(), NoAddress> {
        for (written, meant) in [
            ("192.0.2.10", "192.0.2.10"),
            (" http://192.0.2.10/ ", "192.0.2.10"),
            ("192.0.2.10:80", "192.0.2.10"),
            ("Boiler.example.net:8080", "boiler.example.net:8080"),
            ("[2001:db8::7]", "[2001:db8::7]"),
            ("shelly_1-a.local", "shelly_1-a.local"),
        ] {
            assert_eq!(written.parse::<Address>()?.to_string(), meant);
        }
        let place: Address = "[2001:db8::7]:81".parse()?;
        assert_eq!((place.host(), place.port()), ("2001:db8::7", 81));
        Ok(())
    }

    #[test]
    fn what_is_no_address_is_named() {
        for written in [
            "",
            "http://",
            "192.0.2.10:0",
            "192.0.2.10:x",
            "192.0.2.310",
            "192.0.2",
            "192,0,2,10",
            "[hall]",
        ] {
            let error = written
                .parse::<Address>()
                .map_err(|error| error.to_string());
            let said = format!(
                "`{written}` is not the address of a Shelly device — write it like 192.0.2.10"
            );
            assert_eq!(error, Err(said));
        }
    }

    #[test]
    fn a_password_in_an_address_is_not_repeated() {
        for text in ["http://admin:open@192.0.2.10", "admin:o@pen@192.0.2.10"] {
            let error = text.parse::<Address>().err().map(|error| error.to_string());
            let error = error.unwrap_or_default();
            assert!(error.starts_with("`…@192.0.2.10` is not"), "{error}");
            assert!(!error.contains("pen"), "{error}");
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Where a strip is in the network of the house.

use hyper::http::uri::Authority;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;
use thiserror::Error;

/// Where a strip is reached: a name or a number, `192.0.2.10` say, with
/// `:8080` behind it if it is not at the usual door.
///
/// What a person copies from the browser is taken as well:
/// `http://192.0.2.10/`. Two of them are the same if they lead to the same place.
#[derive(Debug, Clone)]
pub struct Address {
    host: String,
    port: u16,
    written: String,
}

/// The address is none.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not the address of a light strip — write it like 192.0.2.10")]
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

    /// The same for a question to the strip: without the port if it is the usual
    /// one.
    pub(super) fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match self.port {
            80 => host,
            port => format!("{host}:{port}"),
        }
    }
}

impl PartialEq for Address {
    fn eq(&self, other: &Self) -> bool {
        (&self.host, self.port) == (&other.host, other.port)
    }
}

impl Eq for Address {}

impl Hash for Address {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.host, self.port).hash(state);
    }
}

impl FromStr for Address {
    type Err = NoAddress;

    fn from_str(text: &str) -> Result<Self, NoAddress> {
        let read = || {
            let written = text.trim();
            let text = written.strip_prefix("http://").unwrap_or(written);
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
            let host = bare.unwrap_or(host).to_ascii_lowercase();
            let written = written.to_owned();
            (!host.is_empty()).then_some(Self {
                host,
                port,
                written,
            })
        };
        read().ok_or_else(|| NoAddress(text.chars().take(100).collect()))
    }
}

/// As somebody has written it: they look for it where they did that.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_is_asked_by_the_short_form_of_its_address() -> Result<(), NoAddress> {
        for (written, short) in [
            ("http://Strip.example.net:80/", "strip.example.net"),
            ("192.0.2.10:8080", "192.0.2.10:8080"),
            ("[2001:db8::7]", "[2001:db8::7]"),
            ("[2001:DB8::7]:81", "[2001:db8::7]:81"),
        ] {
            assert_eq!(written.parse::<Address>()?.authority(), short);
        }
        Ok(())
    }
}

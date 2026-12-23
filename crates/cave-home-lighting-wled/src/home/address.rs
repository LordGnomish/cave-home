// SPDX-License-Identifier: Apache-2.0
//! Where a strip is in the network of the house.

use hyper::http::uri::Authority;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Where a strip is reached: a name or a number, `192.0.2.10` say, with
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
}

impl FromStr for Address {
    type Err = NoAddress;

    fn from_str(text: &str) -> Result<Self, NoAddress> {
        let read = || {
            let text = text.trim();
            let text = text.strip_prefix("http://").unwrap_or(text);
            let text = text.strip_suffix('/').unwrap_or(text);
            // Names and passwords are not for here.
            let is_plain = !text.contains(['@', '/', '?', '#']);
            let place: Authority = is_plain.then(|| text.parse().ok()).flatten()?;
            let port = match place.as_str().strip_prefix(place.host()) {
                Some("") => 80,
                Some(port) => port
                    .strip_prefix(':')?
                    .parse()
                    .ok()
                    .filter(|port| *port > 0)?,
                None => return None,
            };
            let host = place.host();
            let bare = host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'));
            let host = bare.unwrap_or(host).to_ascii_lowercase();
            (!host.is_empty()).then_some(Self { host, port })
        };
        read().ok_or_else(|| NoAddress(text.chars().take(100).collect()))
    }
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

// SPDX-License-Identifier: Apache-2.0
//! Whom a weather service can reach about a home.

use crate::WeatherError;
use reqwest::Url;
use std::fmt;

/// No address of a mailbox is longer (RFC 5321, section 4.5.3.1).
const LONGEST: usize = 254;

/// The names that stand in examples, and belong to nobody (RFC 2606, section 3).
const EXAMPLES: [&str; 3] = ["example.com", "example.net", "example.org"];

/// A mail address, or the address of a page that names one. The service hears it
/// with each request, and nobody else: it is in no message and in no line of the
/// log.
#[derive(Clone, PartialEq, Eq)]
pub struct Contact(String);

impl fmt::Debug for Contact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Contact(..)")
    }
}

impl Contact {
    /// # Errors
    /// `text` is neither of the two, or only an example.
    pub fn new(text: &str) -> Result<Self, WeatherError> {
        let text = text.trim();
        // It stands between brackets in a line of the request.
        let is_plain = |byte: u8| byte.is_ascii_graphic() && !b"()<>\"\\,;".contains(&byte);
        let is_one = text.len() <= LONGEST
            && text.bytes().all(is_plain)
            && (is_mail_address(text) || is_page(text));
        if !is_one {
            return Err(WeatherError::Contact);
        }
        let host = text.split_once('@').map(|(_, host)| host.to_owned());
        let host = host.or_else(|| Url::parse(text).ok()?.host_str().map(str::to_owned));
        let host = host.unwrap_or_default().to_ascii_lowercase();
        let example = EXAMPLES.into_iter().find(|example| *example == host);
        example.map_or_else(
            || Ok(Self(text.to_owned())),
            |example| Err(WeatherError::Example(example)),
        )
    }

    /// For the note that only the home can read.
    pub(crate) fn text(&self) -> &str {
        &self.0
    }

    /// How a home calls itself when it asks.
    pub(crate) fn user_agent(&self) -> String {
        format!("cave-home ({})", self.0)
    }
}

fn is_mail_address(text: &str) -> bool {
    let is_part = |part: &str| {
        let is_letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        !part.is_empty() && part.bytes().all(is_letter)
    };
    text.split_once('@').is_some_and(|(name, host)| {
        !name.is_empty() && host.contains('.') && host.split('.').all(is_part)
    })
}

fn is_page(text: &str) -> bool {
    Url::parse(text).is_ok_and(|url| {
        matches!(url.scheme(), "https" | "http")
            && url.host_str().is_some_and(|host| host.contains('.'))
            && url.username().is_empty()
            && url.password().is_none()
    })
}

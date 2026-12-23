// SPDX-License-Identifier: Apache-2.0
//! Where a calendar is on the internet. Whoever knows the address of a private
//! calendar can read it, so nothing here ever says one: no error, no line in
//! the log and no `{:?}`.

use super::CalendarError;
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::fmt;

/// The address of a calendar, with a name and a password if it needs them.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    url: Url,
    sign_in: Option<(String, String)>,
}

/// Says that there is one, and not which.
impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address(…)")
    }
}

impl Address {
    /// The address `text`. It begins with `https://`, or with `webcal://`, which
    /// means the same here. One with `http://` is taken as well, for a calendar
    /// in the own network: whoever writes that wants it.
    ///
    /// # Errors
    /// [`CalendarError::Address`], which does not say what stands there.
    pub fn new(text: &str) -> Result<Self, CalendarError> {
        let text = text.trim();
        // The rules for addresses let nobody change `webcal` into `https`
        // later.
        let is_webcal = text
            .get(..9)
            .is_some_and(|start| start.eq_ignore_ascii_case("webcal://"));
        let text = if is_webcal {
            format!("https://{}", text.get(9..).unwrap_or_default())
        } else {
            text.to_owned()
        };
        let mut url = Url::parse(&text).map_err(|_| CalendarError::Address)?;
        if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
            return Err(CalendarError::Address);
        }
        url.set_fragment(None);
        // A name and a password can stand in the address itself.
        let plain = |text: &str| {
            let text = percent_encoding::percent_decode_str(text);
            text.decode_utf8_lossy().into_owned()
        };
        let sign_in = (!url.username().is_empty()).then(|| {
            (
                plain(url.username()),
                plain(url.password().unwrap_or_default()),
            )
        });
        let _ = url.set_username("");
        let _ = url.set_password(None);
        Ok(Self { url, sign_in })
    }

    /// The same for a calendar that asks who wants to read it.
    #[must_use]
    pub fn with_sign_in(mut self, name: &str, password: &str) -> Self {
        self.sign_in = Some((name.to_owned(), password.to_owned()));
        self
    }

    pub(super) const fn url(&self) -> &Url {
        &self.url
    }

    /// The name and the password, for this server and no other one that it sends
    /// the home on to.
    pub(super) fn sign_in(&self, url: &Url) -> Option<&(String, String)> {
        let is_same = self.url.origin() == url.origin();
        self.sign_in.as_ref().filter(|_| is_same)
    }

    /// What tells this address from others, and does not say it.
    pub(super) fn mark(&self) -> String {
        let name = self.sign_in.as_ref().map_or("", |(name, _)| name);
        mark(format!("{name}\n{}", self.url).as_bytes())
    }
}

/// Where a server sends the home on to with `location`. Only to an address with
/// `https`, whatever the first one was, and without a name and a password.
pub(super) fn next(from: &Url, location: &str) -> Option<Url> {
    let mut url = from
        .join(location)
        .ok()
        .filter(|url| url.scheme() == "https")?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    Some(url)
}

/// The SHA-256 of `bytes`, in letters.
pub(super) fn mark(bytes: &[u8]) -> String {
    use fmt::Write as _;
    let mut mark = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(mark, "{byte:02x}");
    }
    mark
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() -> Result<(), CalendarError> {
        for (text, expected) in [
            (
                "https://example.org/a.ics?key=1#x",
                "https://example.org/a.ics?key=1",
            ),
            (" webcal://example.org/a.ics ", "https://example.org/a.ics"),
            ("WebCal://example.org/a.ics", "https://example.org/a.ics"),
            ("http://192.0.2.7:8080/a.ics", "http://192.0.2.7:8080/a.ics"),
        ] {
            assert_eq!(Address::new(text)?.url().as_str(), expected);
        }
        for text in [
            "",
            "bins.ics",
            "example.org/a.ics",
            "file:///etc/passwd",
            "ftp://example.org/a.ics",
            "https://",
            "webcal",
            "data:text/calendar,x",
        ] {
            assert_eq!(Address::new(text), Err(CalendarError::Address), "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_name_and_a_password_are_for_one_server() -> Result<(), CalendarError> {
        let address = Address::new("https://ay%C5%9Fe:p%3Aw@example.org/a.ics")?;
        assert_eq!(address.url().as_str(), "https://example.org/a.ics");
        let expected = ("ayşe".to_owned(), "p:w".to_owned());
        let sent = |to: &str| Url::parse(to).ok().map(|to| address.sign_in(&to).cloned());
        assert_eq!(sent("https://example.org/b.ics"), Some(Some(expected)));
        for other in [
            "https://example.net/a.ics",
            "http://example.org/",
            "https://example.org:8443/",
        ] {
            assert_eq!(sent(other), Some(None), "{other}");
        }
        Ok(())
    }

    #[test]
    fn only_https_behind_the_first_address() -> Result<(), CalendarError> {
        for (from, location, expected) in [
            (
                "https://example.org/a/b.ics",
                "../c.ics",
                Some("https://example.org/c.ics"),
            ),
            (
                "https://example.org/a",
                "https://example.net/b",
                Some("https://example.net/b"),
            ),
            (
                "https://example.org/a",
                "https://x:y@example.net/b",
                Some("https://example.net/b"),
            ),
            ("https://example.org/a", "http://example.org/b", None),
            ("http://example.org/a", "/b", None),
            (
                "http://example.org/a",
                "https://example.org/a",
                Some("https://example.org/a"),
            ),
            ("https://example.org/a", "file:///etc/passwd", None),
            ("https://example.org/a", "https://", None),
        ] {
            let next = next(Address::new(from)?.url(), location);
            assert_eq!(
                next.as_ref().map(Url::as_str),
                expected,
                "{from} {location}"
            );
        }
        Ok(())
    }

    #[test]
    fn nothing_says_an_address() -> Result<(), CalendarError> {
        let address = Address::new("https://example.org/private-12345/a.ics")?;
        let address = address.with_sign_in("ayse", "geheim");
        assert_eq!(
            format!("{address:?} {:?}", Some(&address)),
            "Address(…) Some(Address(…))"
        );
        assert!(!address.mark().contains("12345"));
        Ok(())
    }
}

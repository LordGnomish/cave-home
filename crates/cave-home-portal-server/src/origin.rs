// SPDX-License-Identifier: Apache-2.0
//! Where a form comes from.
//!
//! A page from anywhere can have a form that goes to the address of the home.
//! A browser says which page it was: with `Origin` (Fetch, "append a request
//! `Origin` header"), and over HTTPS also with `Sec-Fetch-Site` (Fetch Metadata
//! Request Headers). Both have to name the home itself, as `Host` names it. A
//! browser that says neither is taken at its word; its form still needs the
//! token of a page of the home.
//!
//! A proxy in front of the home has to pass on `Host` as it is. Behind one that
//! does not, every form seems to come from elsewhere.

use crate::settings::Log;
use crate::words;
use hyper::HeaderMap;
use hyper::header::{HeaderName, ORIGIN};
use parking_lot::Mutex;
use std::time::Duration;
use tokio::time::Instant;

const SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

/// How long the log says nothing more about a page that has another name.
const BETWEEN_LINES: Duration = Duration::from_secs(60 * 60);

/// As much of a name goes to the log. A browser may send one of any length.
const LONGEST_NAME: usize = 100;

/// Looks at where the forms for a home come from.
pub struct Origins {
    log: Log,
    /// When the log was told last.
    said: Mutex<Option<Instant>>,
}

impl Origins {
    pub const fn new(log: Log) -> Self {
        Self {
            log,
            said: Mutex::new(None),
        }
    }

    /// Whether a form with these headers comes from a page of the home at
    /// `host`, as far as the browser says.
    ///
    /// When the page has another name the log is told now and then. With a
    /// proxy that is how it looks to everybody, and only the person at the hub
    /// can do something about it.
    pub fn is_home(&self, headers: &HeaderMap, host: &str) -> bool {
        let is_home = is_home(headers, host);
        if !is_home {
            let mut origins = headers.get_all(ORIGIN).iter();
            let elsewhere = origins.find_map(|origin| {
                let origin = origin.to_str().ok()?;
                address(origin)
                    .is_some_and(|address| !address.eq_ignore_ascii_case(host))
                    .then_some(origin)
            });
            if let Some(origin) = elsewhere {
                self.say(origin, host);
            }
        }
        is_home
    }

    fn say(&self, origin: &str, host: &str) {
        let now = Instant::now();
        let is_recent = |said| now.saturating_duration_since(said) < BETWEEN_LINES;
        let mut said = self.said.lock();
        if said.is_some_and(is_recent) {
            return;
        }
        *said = Some(now);
        drop(said);
        let beginning = |name: &str| name.chars().take(LONGEST_NAME).collect::<String>();
        let line = words::has_two_names(&beginning(origin), &beginning(host));
        self.log.line(&line);
    }
}

/// The name in an origin of the web. With HTTPS it may be the home as well,
/// behind a proxy that has it.
fn address(origin: &str) -> Option<&str> {
    origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
}

fn is_home(headers: &HeaderMap, host: &str) -> bool {
    let is_at_host = |origin: &str| {
        let address = address(origin);
        address.is_some_and(|address| address.eq_ignore_ascii_case(host))
    };
    // `none` is a form that a person sends again with the means of the browser
    // itself. No page can bring that about.
    let is_own = |site: &str| ["same-origin", "none"].contains(&site);
    all(headers, &ORIGIN, is_at_host) && all(headers, &SITE, is_own)
}

/// Whether every value of the header `name` is as it should be.
fn all(headers: &HeaderMap, name: &HeaderName, is_right: impl Fn(&str) -> bool) -> bool {
    let mut values = headers.get_all(name).iter();
    values.all(|value| value.to_str().is_ok_and(&is_right))
}

#[cfg(test)]
mod tests {
    use super::{BETWEEN_LINES, LONGEST_NAME, Origins, is_home};
    use crate::testing::{Lines, TestResult};
    use hyper::HeaderMap;
    use hyper::header::{HeaderName, HeaderValue, ORIGIN};
    use std::time::Duration;
    use tokio::time::advance;

    #[tokio::test(start_paused = true)]
    async fn the_log_is_told_of_another_name_once_an_hour() -> TestResult {
        let said = Lines::default();
        let origins = Origins::new(said.log());
        let from = |origin: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(ORIGIN, HeaderValue::from_str(origin)?);
            assert!(!origins.is_home(&headers, "192.0.2.10:8123"));
            Ok::<_, hyper::header::InvalidHeaderValue>(said.take())
        };
        let name = "https://home.example.org";
        let lines = from(name)?;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(name), "{lines:?}");
        assert!(lines[0].contains("192.0.2.10:8123"), "{lines:?}");
        advance(BETWEEN_LINES.saturating_sub(Duration::from_millis(1))).await;
        assert_eq!(from(name)?, [""; 0]);
        advance(Duration::from_millis(1)).await;
        // A page that says nothing about its name is no reason for a line.
        assert_eq!(from("null")?, [""; 0]);
        let long = format!("{name}/{}", "x".repeat(10_000));
        let lines = from(&long)?;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&long[..LONGEST_NAME]), "{lines:?}");
        assert!(!lines[0].contains(&long[..=LONGEST_NAME]), "{lines:?}");
        Ok(())
    }

    #[test]
    fn a_form_comes_from_the_home_or_from_somewhere_else() {
        let host = "hub.example.org:8123";
        for (origins, sites, expected) in [
            (&["http://hub.example.org:8123"][..], &[][..], true),
            (&["https://hub.example.org:8123"], &["same-origin"], true),
            (&["http://HUB.example.org:8123"], &[], true),
            (&["http://hub.example.org:8123"], &["none"], true),
            (&[], &["same-origin"], true),
            (&[], &[], true),
            // Another port, name or kind of address, and no address.
            (&["http://hub.example.org"], &[], false),
            (&["http://hub.example.org:8124"], &[], false),
            (&["http://hub.example.org:81234"], &[], false),
            (&["http://hub.example.org:8123.example.net"], &[], false),
            (&["http://example.net/hub.example.org:8123"], &[], false),
            (&["ws://hub.example.org:8123"], &[], false),
            (&["hub.example.org:8123"], &[], false),
            (&["null"], &[], false),
            (&[""], &[], false),
            (&["http://hub.example.org:8123", "null"], &[], false),
            // The browser knows better than the address.
            (&["http://hub.example.org:8123"], &["cross-site"], false),
            (&["http://hub.example.org:8123"], &["same-site"], false),
            (&[], &["cross-site"], false),
            (&[], &["Same-Origin"], false),
        ] {
            let mut headers = HeaderMap::new();
            for (name, values) in [("origin", origins), ("sec-fetch-site", sites)] {
                for value in values {
                    let name = HeaderName::from_static(name);
                    headers.append(name, HeaderValue::from_static(value));
                }
            }
            assert_eq!(is_home(&headers, host), expected, "{headers:?}");
        }
    }
}

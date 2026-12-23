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
//! A proxy in front of the home has to pass on `Host` as it is.

use hyper::HeaderMap;
use hyper::header::{HeaderName, ORIGIN};

const SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

/// Whether a form with these headers comes from a page of the home at `host`,
/// as far as the browser says.
pub fn is_home(headers: &HeaderMap, host: &str) -> bool {
    let is_at_host = |origin: &str| {
        // With HTTPS it is the home as well, behind a proxy that has it.
        let address = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"));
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
    use super::is_home;
    use hyper::HeaderMap;
    use hyper::header::{HeaderName, HeaderValue};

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

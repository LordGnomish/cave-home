// SPDX-License-Identifier: Apache-2.0
//! For whom a proxy asks.
//!
//! A proxy adds the address it was reached from at the end of `X-Forwarded-For`. In
//! front of that there can be anything: whoever comes to the proxy may have sent the
//! header along. So it is read from the end, past the proxies of the household, and
//! the first address that is none of them is the one. Home Assistant does the same
//! (`homeassistant/components/http/forwarded.py`, release 2026.12.3).

use cave_home_tls::Network;
use hyper::HeaderMap;
use hyper::header::HeaderName;
use std::net::{IpAddr, SocketAddr};

pub const FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const HOST: HeaderName = HeaderName::from_static("x-forwarded-host");

/// What a proxy of the household says.
#[derive(Debug, PartialEq, Eq)]
pub struct Forwarded {
    /// Whom it asks for, or the last proxy on the way of whom that is known.
    pub address: IpAddr,
    /// Whether they have come to it over HTTPS, if it says so.
    pub is_encrypted: Option<bool>,
    /// The name they have asked for, if it says so.
    pub host: Option<String>,
}

/// What the proxy at `peer`, one of `proxies`, says in `headers`.
pub fn read(headers: &HeaderMap, peer: IpAddr, proxies: &[Network]) -> Forwarded {
    let chain: Vec<&str> = values(headers, &FOR).collect();
    let mut address = peer;
    let mut place = None;
    for (index, value) in chain.iter().enumerate().rev() {
        // Whatever stands in front of something that is no address is no better.
        let Some(next) = address_in(value) else { break };
        address = next;
        place = Some(index);
        if !proxies.iter().any(|proxy| proxy.has(next)) {
            break;
        }
    }
    let protos: Vec<&str> = values(headers, &PROTO).collect();
    let proto = match (protos.as_slice(), place) {
        ([only], _) => Some(*only),
        // One for each of the addresses.
        (all, Some(place)) if all.len() == chain.len() => all.get(place).copied(),
        (all, _) => all.last().copied(),
    };
    Forwarded {
        address,
        is_encrypted: proto.map(|proto| proto.eq_ignore_ascii_case("https")),
        host: values(headers, &HOST)
            .last()
            .filter(|host| !host.is_empty())
            .map(str::to_owned),
    }
}

/// The values of a list that may stand in several headers (RFC 9110, section 5.3).
/// Something that is no text counts as an empty one.
fn values<'h>(headers: &'h HeaderMap, name: &HeaderName) -> impl Iterator<Item = &'h str> {
    let lines = headers.get_all(name).iter();
    lines.flat_map(|line| line.to_str().unwrap_or_default().split(',').map(str::trim))
}

/// Some proxies write the port as well.
fn address_in(text: &str) -> Option<IpAddr> {
    let address = text.parse().ok();
    let address = address.or_else(|| Some(text.parse::<SocketAddr>().ok()?.ip()));
    let address = address.or_else(|| {
        let inside = text.strip_prefix('[')?.strip_suffix(']')?;
        inside.parse().ok()
    });
    address.map(|address: IpAddr| address.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::{Forwarded, read};
    use crate::testing::{TestError, TestResult};
    use hyper::HeaderMap;
    use hyper::header::{HeaderName, HeaderValue};

    fn said(headers: &[(&'static str, &str)]) -> Result<Forwarded, TestError> {
        let mut all = HeaderMap::new();
        for (name, value) in headers {
            let value = HeaderValue::from_bytes(value.as_bytes())?;
            all.append(HeaderName::from_static(name), value);
        }
        let proxies = ["192.0.2.0/28".parse()?, "2001:db8:1::/48".parse()?];
        Ok(read(&all, "192.0.2.2".parse()?, &proxies))
    }

    #[test]
    fn the_last_address_that_is_no_proxy_is_the_one() -> TestResult {
        for (lines, expected) in [
            (&["198.51.100.7"][..], "198.51.100.7"),
            // Whoever comes can say anything in front.
            (&["203.0.113.1, 198.51.100.7"], "198.51.100.7"),
            (&["203.0.113.1", "198.51.100.7"], "198.51.100.7"),
            (&["198.51.100.7, 192.0.2.3"], "198.51.100.7"),
            (&["198.51.100.7,192.0.2.3,2001:db8:1::9"], "198.51.100.7"),
            // All of them are proxies.
            (&["192.0.2.4, 192.0.2.3"], "192.0.2.4"),
            (&["198.51.100.7:4711"], "198.51.100.7"),
            (&["[2001:db8:2::7]:4711"], "2001:db8:2::7"),
            (&["[2001:db8:2::7]"], "2001:db8:2::7"),
            (&["::ffff:198.51.100.7"], "198.51.100.7"),
            // No address, and nothing that stands in front of one counts.
            (&["unknown"], "192.0.2.2"),
            (&["198.51.100.7, unknown"], "192.0.2.2"),
            (&["198.51.100.7, unknown, 192.0.2.3"], "192.0.2.3"),
            (&["198.51.100.7, "], "192.0.2.2"),
            (&["198.51.100.7, \u{fc}"], "192.0.2.2"),
            (&[], "192.0.2.2"),
        ] {
            let headers: Vec<_> = lines
                .iter()
                .map(|line| ("x-forwarded-for", *line))
                .collect();
            assert_eq!(said(&headers)?.address.to_string(), expected, "{lines:?}");
        }
        Ok(())
    }

    #[test]
    fn the_proxy_says_how_and_under_which_name_somebody_came() -> TestResult {
        let two = "198.51.100.7, 192.0.2.3";
        for (addresses, proto, expected) in [
            (two, "https", Some(true)),
            (two, "HTTPS", Some(true)),
            (two, "http", Some(false)),
            (two, "https, http", Some(true)),
            (two, "http, https", Some(false)),
            (two, "https, https, http", Some(false)),
            (two, "", Some(false)),
        ] {
            let headers = [("x-forwarded-for", addresses), ("x-forwarded-proto", proto)];
            assert_eq!(said(&headers)?.is_encrypted, expected, "{proto}");
        }
        let nothing = said(&[("x-forwarded-for", two)])?;
        assert_eq!((nothing.is_encrypted, nothing.host), (None, None));
        let host = |host| Ok::<_, TestError>(said(&[("x-forwarded-host", host)])?.host);
        assert_eq!(
            host("home.example.org")?.as_deref(),
            Some("home.example.org")
        );
        assert_eq!(
            host("a.example, home.example.org")?.as_deref(),
            Some("home.example.org")
        );
        assert_eq!(host("")?, None);
        Ok(())
    }
}

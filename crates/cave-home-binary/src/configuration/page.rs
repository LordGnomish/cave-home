// SPDX-License-Identifier: Apache-2.0
//! `http:`: how the page of the home is reached, with the names of Home Assistant
//! (<https://www.home-assistant.io/integrations/http/>, `HTTP_SCHEMA` in
//! `homeassistant/components/http/__init__.py` of release 2026.12.3). That release
//! takes the section into a store of its own once and asks people to remove it; here it
//! goes on to count. Two fields are ours:
//!
//! - `https_only`: whether a plain request is led to the encrypted page. With a
//!   certificate of the household it is, as in Home Assistant, and without one it is
//!   answered.
//! - `strict_transport_security`: whether browsers are to remember that.

use super::{Reading, Section};
use cave_home_configuration::{Expected, Node};
use cave_home_tls::{Files, Network};
use std::net::IpAddr;
use std::path::Path;

const NAME: &str = "http";

/// What Home Assistant has as well, and this home does nothing with yet.
const UNUSED: [&str; 7] = [
    "base_url",
    "cors_allowed_origins",
    "ip_ban_enabled",
    "login_attempts_threshold",
    "ssl_peer_certificate",
    "ssl_profile",
    "use_x_frame_options",
];

/// What somebody has written about the page. The default is a home without it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageSettings {
    /// The address and the port that it is on.
    pub host: Option<IpAddr>,
    pub port: Option<u16>,
    /// The certificate that the household brings.
    pub certificate: Option<Files>,
    pub https_only: Option<bool>,
    pub transport_security: Option<bool>,
    /// The proxies that are believed.
    pub proxies: Vec<Network>,
}

impl PageSettings {
    /// What the household has written.
    pub fn read(reading: &mut Reading) -> Self {
        let folder = reading.folder().to_owned();
        let read = reading.section(NAME, |section| from_section(section, &folder));
        read.unwrap_or_default()
    }

    /// Whether plain requests are led to the encrypted page.
    #[must_use]
    pub const fn is_https_only(&self) -> bool {
        match self.https_only {
            Some(is_so) => is_so,
            None => self.certificate.is_some(),
        }
    }
}

fn from_section(section: &Section<'_>, folder: &Path) -> Option<PageSettings> {
    let block = section
        .one()?
        .block("the page of your home", section.found)?;
    let file = |node: &Node| {
        let name = node.to_text()?.trim();
        let expected = Expected::Said("the name of a file, such as `/ssl/fullchain.pem`");
        (!name.is_empty())
            .then(|| folder.join(name))
            .ok_or(expected)
    };
    let certificate = block.take("ssl_certificate", file);
    let key = block.take("ssl_key", file);
    if key.is_some() && block.field("ssl_certificate").is_none() {
        let what = "`ssl_key` needs `ssl_certificate` as well";
        section.found.problem(block.place(), what);
    }
    let port = block.take("server_port", |node| node.to_whole(1..=65_535));
    let is_believed = block.take("use_x_forwarded_for", Node::to_bool);
    let proxies = block.field("trusted_proxies").map(|field| {
        let proxies = one_or_more(&field.value).iter().filter_map(|node| {
            let what = "an address or a network, such as `192.0.2.7` or `192.0.2.0/24`";
            let read = |node: &Node| node.to_parsed::<Network>(what);
            section.found.value("trusted_proxies", node, read)
        });
        proxies.collect::<Vec<_>>()
    });
    for (is_there, missing) in [
        (
            proxies.is_some() && is_believed.is_none(),
            "use_x_forwarded_for",
        ),
        (
            proxies.is_none() && is_believed == Some(true),
            "trusted_proxies",
        ),
    ] {
        if is_there && block.field(missing).is_none() {
            let what = format!("a proxy needs `{missing}` as well");
            section.found.problem(block.place(), what);
        }
    }
    let host = block.field("server_host").and_then(|field| {
        let [only] = one_or_more(&field.value) else {
            let what = "`server_host` needs one address, such as `192.0.2.7`: your home listens at \
                        one of them, or at all of them if you leave this out";
            section.found.problem(&field.value.place, what);
            return None;
        };
        let read = |node: &Node| node.to_parsed("an address, such as `192.0.2.7`");
        section.found.value("server_host", only, read)
    });
    let settings = PageSettings {
        host,
        port: port.and_then(|port| u16::try_from(port).ok()),
        // The key can stand in the same file.
        certificate: certificate.map(|certificate| Files {
            key: key.unwrap_or_else(|| certificate.clone()),
            certificate,
        }),
        https_only: block.take("https_only", Node::to_bool),
        transport_security: block.take("strict_transport_security", Node::to_bool),
        proxies: proxies
            .filter(|_| is_believed == Some(true))
            .unwrap_or_default(),
    };
    block.unused(&UNUSED);
    block.finish();
    Some(settings)
}

/// The nodes of a list, or the only one if it is none.
fn one_or_more(node: &Node) -> &[Node] {
    let items = node.items();
    if items.is_empty() {
        std::slice::from_ref(node)
    } else {
        items
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{home_with, told};
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(fields: &str) -> std::io::Result<(PageSettings, Vec<String>)> {
        let mut reading = home_with(&format!("http: {{{fields}}}\n"))?;
        let settings = PageSettings::read(&mut reading);
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_page_is_reached_as_it_is_written() -> TestResult {
        let (settings, told) = read(
            "server_host: 192.0.2.7, server_port: 8443, ssl_certificate: /ssl/fullchain.pem, \
             ssl_key: privkey.pem, use_x_forwarded_for: true, trusted_proxies: [192.0.2.9, \
             \"2001:db8::/64\"], strict_transport_security: true",
        )?;
        assert_eq!(told, [""; 0]);
        assert_eq!(settings.host, Some("192.0.2.7".parse()?));
        assert_eq!(settings.port, Some(8443));
        let files = settings.certificate.as_ref().ok_or("no certificate")?;
        assert_eq!(files.certificate, Path::new("/ssl/fullchain.pem"));
        // Beside the file of the settings, if it does not say where.
        assert!(files.key.is_absolute() && files.key.ends_with("privkey.pem"));
        assert_eq!(settings.proxies.len(), 2);
        assert_eq!(settings.transport_security, Some(true));
        assert!(settings.is_https_only());
        Ok(())
    }

    #[test]
    fn plain_requests_are_answered_unless_somebody_says_otherwise() -> TestResult {
        for (fields, expected) in [
            ("", false),
            ("server_port: 8124", false),
            ("https_only: true", true),
            ("ssl_certificate: a.pem", true),
            ("ssl_certificate: a.pem, https_only: false", false),
        ] {
            let (settings, told) = read(fields)?;
            assert_eq!(settings.is_https_only(), expected, "{fields}");
            assert_eq!(told, [""; 0]);
        }
        let (settings, _) = read("ssl_certificate: a.pem")?;
        let files = settings.certificate.ok_or("no certificate")?;
        assert_eq!(files.key, files.certificate);
        let (settings, told) = read("use_x_forwarded_for: false, trusted_proxies: 192.0.2.9")?;
        assert_eq!((settings.proxies, told), (Vec::new(), Vec::new()));
        Ok(())
    }

    #[test]
    fn what_is_wrong_is_told_and_nothing_of_it_counts() -> TestResult {
        for (fields, expected) in [
            (
                "ssl_key: a.pem",
                "`ssl_key` needs `ssl_certificate` as well",
            ),
            (
                "use_x_forwarded_for: true",
                "a proxy needs `trusted_proxies` as well",
            ),
            (
                "trusted_proxies: [192.0.2.9]",
                "a proxy needs `use_x_forwarded_for` as well",
            ),
            (
                "use_x_forwarded_for: true, trusted_proxies: [proxy]",
                "`trusted_proxies` needs an address or a network",
            ),
            (
                "server_port: 70000",
                "`server_port` needs a whole number from 1 to 65535",
            ),
            ("server_host: hub", "`server_host` needs an address"),
            (
                "server_host: [192.0.2.7, 192.0.2.8]",
                "`server_host` needs one address",
            ),
            ("https_onyl: true", "did you mean `https_only`?"),
            (
                "ssl_certificate: \"\"",
                "`ssl_certificate` needs the name of a file",
            ),
        ] {
            let (settings, told) = read(fields)?;
            assert_eq!(settings, PageSettings::default(), "{fields}");
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].contains(expected), "{told:?}");
        }
        let (_, told) = read("ip_ban_enabled: true, server_port: 8124")?;
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains("`ip_ban_enabled` of the page of your home is not used yet"),
            "{told:?}"
        );
        Ok(())
    }
}

// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! Connection configuration and SysAP URL derivation.
//!
//! The System Access Point exposes its local API under a fixed prefix:
//! - REST: `https://<host>/fhapi/v1/api/rest`
//! - WebSocket: `wss://<host>/fhapi/v1/api/ws`
//!
//! The host is normalised: any `http(s)://` scheme prefix and trailing slash are
//! stripped so callers may pass either a bare IP/hostname or a full URL.
//!
//! By default the API lives at `https://<host>` (the SysAP serves TLS). An
//! explicit [`ClientConfig::with_origin`] override points the client at a full
//! origin instead — `http://host:port` for a reverse-proxied SysAP, or a local
//! mock server in tests. The WebSocket scheme follows the origin's: `http` →
//! `ws`, `https` → `wss`.

use crate::auth::Credentials;
use reqwest::Url;
use std::fmt;

/// Everything needed to reach one SysAP.
#[derive(Clone)]
pub struct ClientConfig {
    host: String,
    auth: Credentials,
    origin: Option<String>,
    sysap_uuid: Option<String>,
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("host", &without_sign_in(&self.host))
            .field("auth", &self.auth)
            .field("origin", &self.origin.as_deref().map(without_sign_in))
            .field("sysap_uuid", &self.sysap_uuid)
            .finish()
    }
}

/// Whether `address` can be the one of an access point: an address or a name in
/// the network, with a port or without. Nobody has to sign in there for that,
/// and a name and a password have no place in it.
#[must_use]
pub fn is_address(address: &str) -> bool {
    ClientConfig::new(address, Credentials::new("", "")).has_address()
}

/// `address` without what somebody has typed in front of an `@`.
pub(crate) fn without_sign_in(address: &str) -> &str {
    address.rsplit_once('@').map_or(address, |(_, place)| place)
}

impl ClientConfig {
    /// Build a config for `host` (bare host or full URL) with `auth`.
    pub fn new(host: impl AsRef<str>, auth: Credentials) -> Self {
        Self {
            host: normalise_host(host.as_ref()),
            auth,
            origin: None,
            sysap_uuid: None,
        }
    }

    /// Pin the System Access Point UUID datapoint/device paths are addressed by.
    ///
    /// When unset the client learns it from the first `devicelist`/`configuration`
    /// response (the response's top-level key). Set it to skip that lookup.
    #[must_use]
    pub fn with_sysap_uuid(mut self, uuid: impl Into<String>) -> Self {
        self.sysap_uuid = Some(uuid.into());
        self
    }

    /// The pinned SysAP UUID, if any.
    pub fn sysap_uuid(&self) -> Option<&str> {
        self.sysap_uuid.as_deref()
    }

    /// Override the API origin (scheme + host + optional port).
    ///
    /// Pass a full origin such as `http://127.0.0.1:8080` or
    /// `https://sysap.lan:443`. The REST base and WebSocket URL are derived from
    /// it (the WS scheme follows the origin's `http`/`https`), overriding the
    /// default `https://<host>` derivation. Useful behind a reverse proxy and
    /// for pointing the client at a local mock SysAP in tests.
    #[must_use]
    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }

    /// The normalised host (no scheme, no trailing slash).
    pub fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn has_address(&self) -> bool {
        let is_plain = !self.host.is_empty() && !self.host.contains(['/', '\\', '?', '#', '@']);
        is_plain && Url::parse(&self.rest_base_url()).is_ok_and(|url| url.has_host())
    }

    /// The name and the password.
    pub const fn auth(&self) -> &Credentials {
        &self.auth
    }

    /// The REST API base URL, e.g. `https://<host>/fhapi/v1/api/rest`.
    pub fn rest_base_url(&self) -> String {
        format!("{}/fhapi/v1/api/rest", self.http_origin())
    }

    /// The WebSocket URL, e.g. `wss://<host>/fhapi/v1/api/ws`.
    pub fn ws_url(&self) -> String {
        format!("{}/fhapi/v1/api/ws", self.ws_origin())
    }

    /// The HTTP(S) origin REST calls hang off — the override, or `https://<host>`.
    fn http_origin(&self) -> String {
        self.origin.as_ref().map_or_else(
            || format!("https://{}", self.host),
            |o| o.trim_end_matches('/').to_string(),
        )
    }

    /// The WS(S) origin the live socket hangs off, with the scheme mapped from
    /// the HTTP origin (`http` → `ws`, `https` → `wss`).
    fn ws_origin(&self) -> String {
        let http = self.http_origin();
        match http.split_once("://") {
            Some(("https", rest)) => format!("wss://{rest}"),
            Some(("http", rest)) => format!("ws://{rest}"),
            // No recognised scheme: default to secure WS on the bare origin.
            _ => format!("wss://{http}"),
        }
    }
}

/// Strip a leading `http(s)://` scheme and any trailing slash.
fn normalise_host(raw: &str) -> String {
    let raw = raw.trim();
    let no_scheme = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    no_scheme.trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(host: &str) -> ClientConfig {
        ClientConfig::new(host, Credentials::new("u", "p"))
    }

    #[test]
    fn rest_base_url_built() {
        assert_eq!(
            cfg("192.168.1.10").rest_base_url(),
            "https://192.168.1.10/fhapi/v1/api/rest"
        );
    }

    #[test]
    fn ws_url_built() {
        assert_eq!(
            cfg("192.168.1.10").ws_url(),
            "wss://192.168.1.10/fhapi/v1/api/ws"
        );
    }

    #[test]
    fn host_strips_https_scheme() {
        assert_eq!(cfg("https://sysap.local").host(), "sysap.local");
    }

    #[test]
    fn host_strips_trailing_slash() {
        assert_eq!(cfg("sysap.local/").host(), "sysap.local");
    }

    #[test]
    fn auth_is_accessible() {
        let c = cfg("h");
        // cfg() uses Credentials::new("u", "p") → base64("u:p") == "dTpw".
        assert_eq!(c.auth().basic_auth_header_value(), "Basic dTpw");
    }

    #[test]
    fn origin_override_drives_rest_base() {
        let c = cfg("ignored.host").with_origin("http://127.0.0.1:8080");
        assert_eq!(c.rest_base_url(), "http://127.0.0.1:8080/fhapi/v1/api/rest");
    }

    #[test]
    fn origin_override_derives_ws_scheme_from_http() {
        let c = cfg("ignored.host").with_origin("http://127.0.0.1:8080");
        assert_eq!(c.ws_url(), "ws://127.0.0.1:8080/fhapi/v1/api/ws");
    }

    #[test]
    fn origin_override_derives_wss_from_https() {
        let c = cfg("ignored.host").with_origin("https://sysap.lan:443");
        assert_eq!(c.ws_url(), "wss://sysap.lan:443/fhapi/v1/api/ws");
    }

    #[test]
    fn origin_override_trims_trailing_slash() {
        let c = cfg("h").with_origin("http://127.0.0.1:9/");
        assert_eq!(c.rest_base_url(), "http://127.0.0.1:9/fhapi/v1/api/rest");
    }

    #[test]
    fn no_origin_keeps_https_default() {
        assert_eq!(
            cfg("sysap.lan").rest_base_url(),
            "https://sysap.lan/fhapi/v1/api/rest"
        );
        assert_eq!(cfg("sysap.lan").ws_url(), "wss://sysap.lan/fhapi/v1/api/ws");
    }
}

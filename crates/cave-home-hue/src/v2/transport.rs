// SPDX-License-Identifier: Apache-2.0
// Portions of aiohue (Apache-2.0): copyright 2018 Paulus Schoutsen
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@394aa9394838841bbd5358d78edc140766db127c aiohue/v2/__init__.py (request layer)
//! Real CLIP-v2 HTTP transport — a [`V2Request`] implementation backed by
//! `reqwest` + rustls.
//!
//! The Hue bridge exposes the v2 API at `https://<bridge>/clip/v2/...` behind a
//! certificate of its own, which has to be the one it had when it was paired
//! ([`crate::tls`]). Authentication is a single `hue-application-key` header
//! carrying the key the bridge minted at pairing time. No request goes through
//! a proxy or follows a redirect, and none waits without a limit.
//!
//! Gated behind the default-on `runtime` feature; with it off the crate is a
//! pure, dependency-light core tested against in-process stubs.

use crate::errors::{HueError, HueResult};
use crate::tls::BridgeCertificate;
use crate::v2::controllers::base::{V2Envelope, V2Request};
use async_trait::async_trait;
use reqwest::{Client, Method, Response, Url};
use serde_json::Value;
use std::fmt;
use std::net::Ipv6Addr;
use std::sync::Arc;
use std::time::Duration;

/// CLIP-v2 path prefix shared by every resource endpoint.
const CLIP_V2_PREFIX: &str = "clip/v2";

/// The application-key auth header the bridge expects on every v2 request.
/// Source: Hue developer-portal "Authentication" — `hue-application-key`.
pub const APP_KEY_HEADER: &str = "hue-application-key";

/// How long the bridge has to take a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// How long the bridge has for a whole answer. Home Assistant waits as long
/// for the first one (`components/hue/bridge.py`, release 2026.5.2).
pub(crate) const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// After how much silence the operating system asks whether the other end is
/// still there, and how often it does before it gives up on it.
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const KEEP_ALIVE_TRIES: u32 = 3;

/// The longest answer that is read. Everything a full bridge knows is a small
/// part of it.
const LONGEST_ANSWER: usize = 16 * 1024 * 1024;

/// The same for what is asked without a key, of something that may be no
/// bridge at all. A bridge says who it is in some hundred bytes.
const LONGEST_INTRODUCTION: usize = 64 * 1024;

/// A live [`V2Request`] transport pointed at one Hue bridge.
#[derive(Clone)]
pub struct ReqwestTransport {
    client: Client,
    base_url: String,
    app_key: String,
}

/// Without the key.
impl fmt::Debug for ReqwestTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReqwestTransport")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// `https://` and `host`, which is an address or a name, with a port or not,
/// and nothing else.
pub(crate) fn base_url(host: &str) -> HueResult<String> {
    let host = host.trim();
    let host = host
        .parse::<Ipv6Addr>()
        .map_or_else(|_| host.to_owned(), |address| format!("[{address}]"));
    let is_plain = !host.contains(['/', '\\', '?', '#', '@']);
    Url::parse(&format!("https://{host}/"))
        .ok()
        .filter(|url| is_plain && url.has_host())
        .map(|url| format!("https://{}", url.authority()))
        .ok_or_else(|| HueError::Transport(format!("`{host}` is no address")))
}

impl ReqwestTransport {
    /// The way to the bridge at `host`, over HTTPS and only as long as the
    /// bridge has this `certificate`. Without an `app_key` it can be paired and
    /// nothing else.
    pub fn new(host: &str, app_key: &str, certificate: &Arc<BridgeCertificate>) -> HueResult<Self> {
        let base_url = base_url(host)?;
        let tls = certificate
            .client()
            .map_err(|e| HueError::Transport(format!("tls: {e}")))?;
        let client = Client::builder()
            .use_preconfigured_tls(tls)
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_LIMIT)
            .tcp_keepalive(KEEP_ALIVE)
            .tcp_keepalive_interval(KEEP_ALIVE)
            .tcp_keepalive_retries(KEEP_ALIVE_TRIES)
            .build()
            .map_err(|e| HueError::Transport(format!("client build: {e}")))?;
        Ok(Self {
            client,
            base_url,
            app_key: app_key.to_string(),
        })
    }

    /// Connect to an explicit base URL (scheme included), verifying TLS the
    /// usual way. Used by tests (`http://…`) and by callers who pin a CA or
    /// terminate TLS in front of the bridge.
    pub fn with_base_url(base_url: impl Into<String>, app_key: &str) -> HueResult<Self> {
        let client = Client::builder()
            .build()
            .map_err(|e| HueError::Transport(format!("client build: {e}")))?;
        let mut base_url = base_url.into();
        while base_url.ends_with('/') {
            base_url.pop();
        }
        Ok(Self {
            client,
            base_url,
            app_key: app_key.to_string(),
        })
    }

    /// The bridge base URL (no trailing slash), e.g. `https://10.0.0.5`.
    // Not `const fn`: `String::as_str` is only const since 1.87, MSRV is 1.85.
    #[must_use]
    #[allow(clippy::missing_const_for_fn)]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// The long-lived Server-Sent Events endpoint.
    #[must_use]
    pub fn eventstream_url(&self) -> String {
        format!("{}/eventstream/{CLIP_V2_PREFIX}", self.base_url)
    }

    /// The application key (used by the SSE client, which shares it).
    #[must_use]
    #[allow(clippy::missing_const_for_fn)]
    pub fn app_key(&self) -> &str {
        &self.app_key
    }

    /// The shared `reqwest` client (the SSE client reuses it).
    #[must_use]
    pub const fn client(&self) -> &Client {
        &self.client
    }

    /// One request for `path` behind the address of the bridge, with the key
    /// if there is one. Returns the status and the text of the answer.
    pub(crate) async fn exchange(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> HueResult<(u16, String)> {
        let (mut resp, url) = self.send(method, path, body).await?;
        let failed = |e: reqwest::Error| HueError::Transport(format!("request {url}: {e:?}"));
        let longest = if self.app_key.is_empty() {
            LONGEST_INTRODUCTION
        } else {
            LONGEST_ANSWER
        };
        let status = resp.status().as_u16();
        let mut text = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(failed)? {
            text.extend_from_slice(&chunk);
            if text.len() > longest {
                return Err(HueError::Transport(format!("answer of {url}: too long")));
            }
        }
        Ok((status, String::from_utf8_lossy(&text).into_owned()))
    }

    /// The same for the status alone. The text of the answer is not read.
    pub(crate) async fn status(&self, method: Method, path: &str) -> HueResult<u16> {
        let (resp, _) = self.send(method, path, None).await?;
        Ok(resp.status().as_u16())
    }

    /// Send a request. Returns the beginning of the answer, and where it is
    /// from.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> HueResult<(Response, String)> {
        let url = format!("{}/{path}", self.base_url);
        let mut rb = self.client.request(method, &url).timeout(ANSWER_LIMIT);
        if !self.app_key.is_empty() {
            rb = rb.header(APP_KEY_HEADER, &self.app_key);
        }
        if let Some(body) = body {
            rb = rb.json(&body);
        }
        match rb.send().await {
            Ok(resp) => Ok((resp, url)),
            Err(e) => Err(HueError::Transport(format!("request {url}: {e:?}"))),
        }
    }

    async fn execute(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> HueResult<V2Envelope> {
        let path = format!("{CLIP_V2_PREFIX}/{}", path.trim_start_matches('/'));
        let (status, text) = self.exchange(method, &path, body).await?;
        if (200..300).contains(&status) {
            if text.trim().is_empty() {
                return Ok(V2Envelope::default());
            }
            serde_json::from_str(&text).map_err(|e| HueError::Generic(format!("v2 decode: {e}")))
        } else {
            Err(map_status(status, &text))
        }
    }
}

/// Map a non-2xx HTTP status (plus the bridge's body) onto a typed [`HueError`].
pub(crate) fn map_status(status: u16, body: &str) -> HueError {
    let desc = serde_json::from_str::<V2Envelope>(body)
        .ok()
        .and_then(|e| e.errors.into_iter().next())
        .map_or_else(|| body.trim().to_string(), |e| e.description);
    match status {
        401 | 403 => HueError::Unauthorized(desc),
        429 | 503 => HueError::BridgeBusy(desc),
        _ => HueError::Generic(format!("HTTP {status}: {desc}")),
    }
}

#[async_trait]
impl V2Request for ReqwestTransport {
    async fn get(&self, path: &str) -> HueResult<V2Envelope> {
        self.execute(Method::GET, path, None).await
    }
    async fn put(&self, path: &str, body: Value) -> HueResult<V2Envelope> {
        self.execute(Method::PUT, path, Some(body)).await
    }
    async fn post(&self, path: &str, body: Value) -> HueResult<V2Envelope> {
        self.execute(Method::POST, path, Some(body)).await
    }
    async fn delete(&self, path: &str) -> HueResult<V2Envelope> {
        self.execute(Method::DELETE, path, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::models::feature::OnFeature;
    use crate::v2::models::light::LightPut;
    use crate::v2::test_support::{first_request, http_ok, http_status, spawn_mock};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn get_lights_round_trips_over_real_http() -> TestResult {
        let body = r#"{"errors":[],"data":[{"id":"l1","owner":{"rid":"d","rtype":"device"},"on":{"on":true},"mode":"normal","type":"light"}]}"#;
        let (base, caps) = spawn_mock(vec![http_ok(body)]).await?;
        let t = ReqwestTransport::with_base_url(base, "secret-key")?;

        let env = t.get("resource/light").await?;
        let data = env.into_data()?;
        assert_eq!(data.len(), 1);

        let req = first_request(&caps)?;
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/clip/v2/resource/light");
        assert_eq!(req.header("hue-application-key"), Some("secret-key"));
        Ok(())
    }

    #[tokio::test]
    async fn put_light_sends_json_body_and_key() -> TestResult {
        let (base, caps) = spawn_mock(vec![http_ok(
            r#"{"errors":[],"data":[{"rid":"l1","rtype":"light"}]}"#,
        )])
        .await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;

        let put = LightPut {
            on: Some(OnFeature { on: false }),
            ..Default::default()
        };
        t.put("resource/light/l1", serde_json::to_value(&put)?)
            .await?;

        let req = first_request(&caps)?;
        assert_eq!(req.method, "PUT");
        assert_eq!(req.path, "/clip/v2/resource/light/l1");
        assert!(req.body.contains("\"on\":false"), "body={}", req.body);
        assert_eq!(req.header("hue-application-key"), Some("k"));
        Ok(())
    }

    #[tokio::test]
    async fn forbidden_status_maps_to_unauthorized() -> TestResult {
        let (base, _caps) = spawn_mock(vec![http_status(
            403,
            r#"{"errors":[{"description":"unauthorized user"}]}"#,
        )])
        .await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;
        let err = t
            .get("resource/light")
            .await
            .err()
            .ok_or("`get` succeeded against a 403 response")?;
        assert!(matches!(err, HueError::Unauthorized(_)), "got {err:?}");
        Ok(())
    }

    #[tokio::test]
    async fn service_unavailable_maps_to_bridge_busy() -> TestResult {
        let (base, _caps) = spawn_mock(vec![http_status(503, "overloaded")]).await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;
        let err = t
            .get("resource/light")
            .await
            .err()
            .ok_or("`get` succeeded against a 503 response")?;
        assert!(matches!(err, HueError::BridgeBusy(_)), "got {err:?}");
        Ok(())
    }

    #[tokio::test]
    async fn envelope_error_in_200_surfaces_via_into_data() -> TestResult {
        let (base, _caps) = spawn_mock(vec![http_ok(
            r#"{"errors":[{"description":"device busy"}],"data":[]}"#,
        )])
        .await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;
        let env = t.get("resource/light").await?;
        assert!(matches!(env.into_data(), Err(HueError::Generic(_))));
        Ok(())
    }

    #[test]
    fn new_targets_https_self_signed_bridge() -> TestResult {
        let t = ReqwestTransport::new("10.0.0.5", "k", &BridgeCertificate::first())?;
        assert_eq!(t.base_url(), "https://10.0.0.5");
        assert_eq!(t.eventstream_url(), "https://10.0.0.5/eventstream/clip/v2");
        Ok(())
    }

    #[test]
    fn a_host_is_an_address_or_a_name_with_a_port_or_without() {
        for (host, url) in [
            ("192.0.2.10", Some("https://192.0.2.10")),
            (" 192.0.2.10 ", Some("https://192.0.2.10")),
            ("192.0.2.10:8443", Some("https://192.0.2.10:8443")),
            ("bridge.example.com", Some("https://bridge.example.com")),
            ("2001:db8::10", Some("https://[2001:db8::10]")),
            ("[2001:db8::10]:8443", Some("https://[2001:db8::10]:8443")),
            ("", None),
            ("https://192.0.2.10", None),
            ("192.0.2.10/api", None),
            ("a@192.0.2.10", None),
            ("192.0.2.10:port", None),
        ] {
            assert_eq!(base_url(host).ok().as_deref(), url, "{host}");
        }
    }

    #[test]
    fn with_base_url_trims_trailing_slash() -> TestResult {
        let t = ReqwestTransport::with_base_url("http://host:8080/", "k")?;
        assert_eq!(t.base_url(), "http://host:8080");
        Ok(())
    }
}

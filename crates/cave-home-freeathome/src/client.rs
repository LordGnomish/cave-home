// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! The way to a System Access Point: requests over HTTPS, and the WebSocket on
//! which it says what changes.
//!
//! No request goes through a proxy or follows a redirect, none waits without a
//! limit, and no answer is longer than [`LONGEST_ANSWER`]. The other end has to
//! have the certificate it had before ([`crate::tls`]).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use cave_home_free_home::{ChannelId, DatapointId, DeviceSerial, SysAp};
use futures_util::{SinkExt as _, StreamExt as _};
use parking_lot::Mutex;
use reqwest::header::{
    AUTHORIZATION, CONNECTION, HeaderValue, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY,
    SEC_WEBSOCKET_VERSION, UPGRADE,
};
use reqwest::{StatusCode, Upgraded, Url};
use serde_json::Value as Json;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use crate::config::{ClientConfig, without_sign_in};
use crate::error::{FreeAtHomeError, Result};
use crate::event::{FreeAtHomeEvent, parse_ws_frame};
use crate::metrics::Metrics;
use crate::model::DeviceListResponse;
use crate::rest::{HttpMethod, RestRequest};
use crate::tls::AccessPointCertificate;

/// How long the access point has to take a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// How long it has for an answer, and for opening the WebSocket.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// How long it has for the whole configuration, which is a large answer from a
/// small computer.
const CONFIGURATION_LIMIT: Duration = Duration::from_secs(60);

/// The longest answer that is read. A device with four channels takes about ten
/// kilobytes, so this is room for some hundreds of them.
pub const LONGEST_ANSWER: usize = 8 * 1024 * 1024;

/// The longest message on the WebSocket, which can have several whole devices
/// in it.
const LONGEST_MESSAGE: usize = 2 * 1024 * 1024;

/// A connected (or connectable) free@home System Access Point client.
#[derive(Clone)]
pub struct FreeAtHomeClient {
    http: reqwest::Client,
    config: ClientConfig,
    certificate: Arc<AccessPointCertificate>,
    metrics: Arc<Metrics>,
    /// The resolved SysAP UUID (datapoint/device paths are addressed by it).
    /// Seeded from the config override, otherwise learned from the first
    /// devicelist/configuration response. Shared across clones.
    sysap_uuid: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for FreeAtHomeClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FreeAtHomeClient")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl FreeAtHomeClient {
    /// Build a client from a connection config, for the access point with this
    /// `certificate`.
    pub fn new(config: ClientConfig, certificate: &Arc<AccessPointCertificate>) -> Result<Self> {
        let host = config.host();
        let is_plain = !host.is_empty() && !host.contains(['/', '\\', '?', '#', '@']);
        Url::parse(&config.rest_base_url())
            .ok()
            .filter(|url| is_plain && url.has_host())
            .ok_or_else(|| {
                let host = without_sign_in(config.host());
                FreeAtHomeError::Config(if config.host().contains('@') {
                    format!(
                        "the name and the password have no place in the address `{host}`: they \
                         are settings of their own"
                    )
                } else {
                    format!("`{host}` is no address")
                })
            })?;
        let failed = |e: rustls::Error| FreeAtHomeError::Config(e.to_string());
        let http = reqwest::Client::builder()
            .use_preconfigured_tls(certificate.client().map_err(failed)?)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_LIMIT)
            .build()
            .map_err(|e| FreeAtHomeError::Http(e.to_string()))?;
        let seed = config.sysap_uuid().map(ToString::to_string);
        Ok(Self {
            http,
            config,
            certificate: certificate.clone(),
            metrics: Arc::new(Metrics::new()),
            sysap_uuid: Arc::new(Mutex::new(seed)),
        })
    }

    /// The connection config.
    pub const fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// The certificate the access point has to have.
    pub const fn certificate(&self) -> &Arc<AccessPointCertificate> {
        &self.certificate
    }

    /// The shared metrics registry.
    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// The `Authorization` header this client sends.
    pub fn authorization_header(&self) -> String {
        self.config.auth().basic_auth_header_value()
    }

    /// The same, for nobody to print.
    fn signature(&self) -> Result<HeaderValue> {
        let mut value = HeaderValue::from_str(&self.authorization_header())
            .map_err(|e| FreeAtHomeError::Config(e.to_string()))?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// Issue one REST request and return the response body.
    pub async fn send_rest(&self, request: RestRequest) -> Result<String> {
        let url = request.url(&self.config.rest_base_url());
        let builder = match request.method() {
            HttpMethod::Get => self.http.get(url),
            HttpMethod::Put => {
                let body = request.body().unwrap_or_default().to_string();
                self.http.put(url).body(body)
            }
        };
        let limit = match request {
            RestRequest::Configuration => CONFIGURATION_LIMIT,
            _ => ANSWER_LIMIT,
        };
        let start = Instant::now();
        let answer = builder
            .header(AUTHORIZATION, self.signature()?)
            .timeout(limit)
            .send()
            .await;
        let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        if answer.is_ok() {
            self.metrics.observe_latency_ms(elapsed);
        }
        let body = match answer {
            Ok(response) => read(response).await,
            Err(error) => Err(failed(&error)),
        };
        match &body {
            Ok(_) => {}
            Err(FreeAtHomeError::Auth(_)) => self.metrics.record_auth_failure(),
            Err(_) => self.metrics.record_error(),
        }
        body
    }

    /// Fetch everything the access point knows: the devices with their
    /// channels and datapoints, and the plan of the house.
    pub async fn configuration(&self) -> Result<SysAp> {
        let text = self.send_rest(RestRequest::Configuration).await?;
        // Some megabytes of text keep a small computer busy for a while.
        let house = tokio::task::spawn_blocking(move || SysAp::parse_get_all(&text)).await;
        let house = house
            .map_err(|e| FreeAtHomeError::Decode(e.to_string()))?
            .map_err(|e| FreeAtHomeError::Decode(e.to_string()))?;
        self.cache_uuid(&house.id);
        Ok(house)
    }

    /// Fetch the device list.
    pub async fn device_list(&self) -> Result<DeviceListResponse> {
        let response = DeviceListResponse::parse(&self.send_rest(RestRequest::DeviceList).await?)?;
        if let Some(uuid) = response.0.keys().next() {
            self.cache_uuid(uuid);
        }
        Ok(response)
    }

    /// The SysAP UUID datapoint/device paths are addressed by.
    ///
    /// Returns the pinned/cached UUID, otherwise fetches `devicelist` to learn
    /// it (the response's top-level key) and caches it. Errors if the SysAP
    /// reports no installation.
    pub async fn sysap_uuid(&self) -> Result<String> {
        if let Some(uuid) = self.cached_uuid() {
            return Ok(uuid);
        }
        self.device_list().await?;
        self.cached_uuid().ok_or_else(|| {
            FreeAtHomeError::Domain("SysAP returned no System Access Point UUID".to_string())
        })
    }

    fn cached_uuid(&self) -> Option<String> {
        self.sysap_uuid.lock().clone()
    }

    /// Cache the learned UUID (first writer wins; refreshes are idempotent).
    fn cache_uuid(&self, uuid: &str) {
        self.sysap_uuid
            .lock()
            .get_or_insert_with(|| uuid.to_string());
    }

    /// Fetch one device's detail document.
    pub async fn device(&self, serial: DeviceSerial) -> Result<String> {
        let uuid = self.sysap_uuid().await?;
        self.send_rest(RestRequest::device(uuid, serial)).await
    }

    /// Read one datapoint's current wire value.
    pub async fn get_datapoint(
        &self,
        serial: DeviceSerial,
        channel: ChannelId,
        datapoint: DatapointId,
    ) -> Result<String> {
        let uuid = self.sysap_uuid().await?;
        let request = RestRequest::get_datapoint(&uuid, serial, channel, datapoint);
        let answer: Json = serde_json::from_str(&self.send_rest(request).await?)?;
        answer[&uuid]["values"][0]
            .as_str()
            .map(ToString::to_string)
            .ok_or_else(|| FreeAtHomeError::Decode("the answer has no value".to_string()))
    }

    /// Write a value to one input datapoint. It is done when the access point
    /// says that it has taken it.
    pub async fn set_datapoint(
        &self,
        serial: DeviceSerial,
        channel: ChannelId,
        datapoint: DatapointId,
        value: impl Into<String>,
    ) -> Result<()> {
        let uuid = self.sysap_uuid().await?;
        let request = RestRequest::set_datapoint(&uuid, serial, channel, datapoint, value);
        let answer: Json = serde_json::from_str(&self.send_rest(request).await?)?;
        // `{"<uuid>": {"result": "OK"}}`
        let result = answer[&uuid]["result"].as_str().unwrap_or_default();
        if result.eq_ignore_ascii_case("ok") {
            Ok(())
        } else {
            Err(FreeAtHomeError::Refused(format!("it says `{result}`")))
        }
    }

    /// Open the WebSocket. A `ping` goes out after so much silence, and the
    /// connection is lost when there has been none of either for three times
    /// as long.
    pub async fn events(&self, ping: Duration) -> Result<Events> {
        let key = generate_key();
        // It begins as a request like any other: `wss` is `https` until then.
        let url = self.config.ws_url().replacen("ws", "http", 1);
        let request = self
            .http
            .get(url)
            .header(AUTHORIZATION, self.signature()?)
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .header(SEC_WEBSOCKET_KEY, &key);
        let opening = async {
            let answer = request.send().await.map_err(|e| failed(&e))?;
            let status = answer.status();
            if let StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN = status {
                self.metrics.record_auth_failure();
                return Err(FreeAtHomeError::Auth(format!(
                    "SysAP rejected credentials ({status})"
                )));
            }
            let accepted = answer.headers().get(SEC_WEBSOCKET_ACCEPT);
            let is_fine = accepted.is_some_and(|accepted| {
                accepted.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes()
            });
            if !is_fine {
                return Err(FreeAtHomeError::WebSocket(format!(
                    "SysAP returned {status}"
                )));
            }
            answer.upgrade().await.map_err(|e| failed(&e))
        };
        let stream = timeout(ANSWER_LIMIT, opening)
            .await
            .map_err(|_| FreeAtHomeError::WebSocket("no answer in time".to_string()))??;
        let limits = WebSocketConfig {
            max_message_size: Some(LONGEST_MESSAGE),
            max_frame_size: Some(LONGEST_MESSAGE),
            ..WebSocketConfig::default()
        };
        let socket = WebSocketStream::from_raw_socket(stream, Role::Client, Some(limits)).await;
        let now = Instant::now();
        Ok(Events {
            socket,
            ping,
            heard_at: now,
            asked_at: now,
        })
    }
}

/// The text of an answer, if it is one.
async fn read(mut response: reqwest::Response) -> Result<String> {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(FreeAtHomeError::Auth(format!(
            "SysAP rejected credentials ({status})"
        )));
    }
    if status.is_server_error() {
        return Err(FreeAtHomeError::Failed(format!("SysAP returned {status}")));
    }
    if !status.is_success() {
        return Err(FreeAtHomeError::Refused(format!("SysAP returned {status}")));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(&e))? {
        body.extend_from_slice(&chunk);
        if body.len() > LONGEST_ANSWER {
            return Err(FreeAtHomeError::Decode(
                "the answer is too long".to_string(),
            ));
        }
    }
    String::from_utf8(body).map_err(|e| FreeAtHomeError::Decode(e.to_string()))
}

/// Why a request has no answer, with everything behind it: "connection
/// refused" is not in the first sentence.
fn failed(error: &reqwest::Error) -> FreeAtHomeError {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        text = format!("{text}: {error}");
        cause = error.source();
    }
    if error.is_timeout() {
        FreeAtHomeError::Timeout(text)
    } else {
        FreeAtHomeError::Http(text)
    }
}

/// What the access point says on the WebSocket. The connection ends when this
/// is dropped.
pub struct Events {
    socket: WebSocketStream<Upgraded>,
    ping: Duration,
    /// When the last frame came, whatever was in it.
    heard_at: Instant,
    /// When the last ping went.
    asked_at: Instant,
}

impl fmt::Debug for Events {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Events").finish_non_exhaustive()
    }
}

impl Events {
    /// What the next message says, `None` when the access point has ended the
    /// connection. This can be dropped at any time without losing a message.
    pub async fn next(&mut self) -> Result<Option<Vec<FreeAtHomeEvent>>> {
        loop {
            let deaf_at = self.heard_at + 3 * self.ping;
            let ping_at = self.heard_at.max(self.asked_at) + self.ping;
            match timeout_at(deaf_at.min(ping_at), self.socket.next()).await {
                Ok(Some(frame)) => {
                    self.heard_at = Instant::now();
                    match frame.map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))? {
                        Message::Text(text) => {
                            let unreadable = |_| vec![FreeAtHomeEvent::Unreadable];
                            return Ok(Some(parse_ws_frame(&text).unwrap_or_else(unreadable)));
                        }
                        Message::Close(_) => return Ok(None),
                        _ => {}
                    }
                }
                Ok(None) => return Ok(None),
                Err(_) if Instant::now() >= deaf_at => {
                    let silence = "nothing was heard for too long";
                    return Err(FreeAtHomeError::WebSocket(silence.to_string()));
                }
                Err(_) => {
                    self.asked_at = Instant::now();
                    let ping = self.socket.send(Message::Ping(Vec::new()));
                    if let Ok(sent) = timeout_at(deaf_at, ping).await {
                        sent.map_err(|e| FreeAtHomeError::WebSocket(e.to_string()))?;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Credentials;

    fn client(host: &str) -> Result<FreeAtHomeClient> {
        let config = ClientConfig::new(host, Credentials::new("user", "pass"));
        FreeAtHomeClient::new(config, &AccessPointCertificate::new(None))
    }

    #[test]
    fn client_builds_from_config() -> Result<()> {
        assert_eq!(client("192.168.1.10")?.config().host(), "192.168.1.10");
        Ok(())
    }

    #[test]
    fn client_exposes_authorization_header() -> Result<()> {
        let header = client("192.168.1.10")?.authorization_header();
        assert_eq!(header, "Basic dXNlcjpwYXNz");
        Ok(())
    }

    #[test]
    fn an_address_that_is_none_is_said_at_once() {
        for host in [
            "",
            "  ",
            "two words",
            "example.com:x",
            "example.com/x",
            "me@example.com",
        ] {
            let refused = client(host).err();
            assert!(
                matches!(refused, Some(FreeAtHomeError::Config(_))),
                "{host}: {refused:?}"
            );
        }
    }

    #[test]
    fn nobody_reads_the_password_in_a_client() -> Result<()> {
        assert!(!format!("{:?}", client("192.168.1.10")?).contains("pass"));
        Ok(())
    }
}

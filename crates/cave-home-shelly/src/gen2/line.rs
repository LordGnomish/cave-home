// SPDX-License-Identifier: Apache-2.0
//! The line to a device of the second generation and later: a WebSocket on
//! which both sides ask and answer (JSON-RPC,
//! <https://shelly-api-docs.shelly.cloud/gen2/General/RPCProtocol/>). It is the
//! same whether the hub has called the device or the device the hub.

use crate::net::{MOST, NoAnswer, connect};
use crate::value::{Fields, text};
use crate::{Address, thing};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::SEC_WEBSOCKET_PROTOCOL;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// So much is read from a connection at once, and kept for it as long as it lasts.
const READ_AT_ONCE: usize = 4 * 1024;

/// How the hub calls itself. A device tells of changes whoever has asked it
/// something under a name.
const HUB: &str = "cave-home";

/// What a device calls the way it speaks, when it calls the hub.
const PROTOCOL: &str = "json-rpc";

/// What a device has said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// The answer to the call with this number.
    Answer(u64, Result<Value, Failure>),
    /// Something by itself.
    Told { method: String, params: Fields },
    /// Nothing the hub understands. The device is there all the same.
    Nothing,
}

/// Why a device does not do what it is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: i64,
    pub message: String,
}

impl Failure {
    /// Whether the device has no such method. The documentation has no number
    /// for that. Most devices say 404, and a display on the wall says it with
    /// -114, which is otherwise a service that is not there at the moment.
    pub fn is_unknown_method(&self) -> bool {
        let says = |words| self.message.contains(words);
        self.code == 404 || says("No handler") || says("Method not found")
    }
}

/// A line to a device.
pub struct Line {
    stream: WebSocketStream<TcpStream>,
    /// The number of the last call.
    calls: u64,
}

fn limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(READ_AT_ONCE)
        .max_message_size(Some(MOST))
        .max_frame_size(Some(MOST))
}

impl Line {
    /// Call the device at `address`.
    pub async fn open(address: &Address, within: Duration) -> Result<Self, NoAnswer> {
        let connecting = async {
            let stream = connect(address).await?;
            let url = format!("ws://{address}/rpc");
            let opened = tokio_tungstenite::client_async_with_config(url, stream, Some(limits()));
            // Somebody is there, and has no such line.
            opened.await.map_err(|_| NoAnswer::Strange)
        };
        let (stream, _) = timeout(within, connecting)
            .await
            .unwrap_or(Err(NoAnswer::Silence))?;
        Ok(Self { stream, calls: 0 })
    }

    /// Take the call of a device that has connected to the hub.
    pub async fn accept(stream: TcpStream, within: Duration) -> Option<Self> {
        let _ = stream.set_nodelay(true);
        // One that names the way it speaks wants to hear it again.
        let speak = |request: &Request, mut response: Response| {
            let offered = request.headers().get(SEC_WEBSOCKET_PROTOCOL);
            let offered = offered.and_then(|names| names.to_str().ok());
            let is_offered =
                offered.is_some_and(|names| names.split(',').any(|name| name.trim() == PROTOCOL));
            if is_offered {
                let name = HeaderValue::from_static(PROTOCOL);
                response.headers_mut().insert(SEC_WEBSOCKET_PROTOCOL, name);
            }
            Ok(response)
        };
        let accepting =
            tokio_tungstenite::accept_hdr_async_with_config(stream, speak, Some(limits()));
        let stream = timeout(within, accepting).await.ok()?.ok()?;
        Some(Self { stream, calls: 0 })
    }

    /// The address the hub has on this line.
    pub fn own_address(&self) -> Option<IpAddr> {
        Some(self.stream.get_ref().local_addr().ok()?.ip())
    }

    /// The next thing the device says, and what it calls itself. `None` if it
    /// has gone, or said more than any device does.
    pub async fn next(&mut self) -> Option<(Option<String>, Said)> {
        match self.stream.next().await?.ok()? {
            Message::Text(text) => Some(read(&text)),
            Message::Close(_) => None,
            _ => Some((None, Said::Nothing)),
        }
    }

    /// Ask for `method`. Returns the number of the call, `None` if the line is
    /// gone.
    pub async fn ask(
        &mut self,
        method: &str,
        params: Option<Fields>,
        auth: Option<Value>,
        within: Duration,
    ) -> Option<u64> {
        self.calls += 1;
        let mut call = json!({"id": self.calls, "src": HUB, "method": method});
        if let Some(params) = params {
            call["params"] = Value::Object(params);
        }
        if let Some(auth) = auth {
            call["auth"] = auth;
        }
        let sending = self.stream.send(Message::Text(call.to_string().into()));
        matches!(timeout(within, sending).await, Ok(Ok(()))).then_some(self.calls)
    }
}

/// What `text` says, and who says it.
fn read(text: &str) -> (Option<String>, Said) {
    let Ok(mut frame) = serde_json::from_str::<Value>(text) else {
        return (None, Said::Nothing);
    };
    let from = self::text(&frame, &["src"]).map(str::to_owned);
    let method = self::text(&frame, &["method"]).map(str::to_owned);
    if let Some(method) = method {
        let params = thing::fields(frame["params"].take());
        return (from, Said::Told { method, params });
    }
    let Some(id) = frame["id"].as_u64() else {
        return (from, Said::Nothing);
    };
    let answer = if frame["error"].is_object() {
        let error = &frame["error"];
        Err(Failure {
            code: error["code"].as_i64().unwrap_or_default(),
            message: error["message"].as_str().unwrap_or_default().to_owned(),
        })
    } else {
        // `null` is an answer: there is nothing to say.
        Ok(frame["result"].take())
    };
    (from, Said::Answer(id, answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_answers_or_tells_something() {
        let me = || Some("shellyplus1-00005e005301".to_owned());
        for (text, said) in [
            (
                json!({"id": 3, "src": me(), "result": {"was_on": true}}),
                Said::Answer(3, Ok(json!({"was_on": true}))),
            ),
            (
                json!({"id": 4, "src": me(), "error": {"code": -105, "message": "no id 7"}}),
                Said::Answer(
                    4,
                    Err(Failure {
                        code: -105,
                        message: "no id 7".to_owned(),
                    }),
                ),
            ),
            (
                json!({"src": me(), "method": "NotifyStatus", "params": {"ts": 1.5}}),
                Said::Told {
                    method: "NotifyStatus".to_owned(),
                    params: thing::fields(json!({"ts": 1.5})),
                },
            ),
            (json!({"src": me()}), Said::Nothing),
        ] {
            assert_eq!(read(&text.to_string()), (me(), said));
        }
        assert_eq!(read("not json"), (None, Said::Nothing));
        assert_eq!(read("[]"), (None, Said::Nothing));
    }
}

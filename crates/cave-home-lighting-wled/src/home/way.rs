// SPDX-License-Identifier: Apache-2.0
//! The way to a strip through the network of the house: one question and its
//! answer over HTTP, and the connection on which it tells of changes.
//!
//! Every step has a time and every answer a size. Nothing here starts a task:
//! whoever drops one of these futures has closed the connection.

use super::Address;
use futures::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{CONNECTION, CONTENT_TYPE, HOST};
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The most a strip says about itself at once. With 64 parts and long names it
/// is a tenth of that.
pub const REPORT: usize = 256 * 1024;

/// The most there can be before the answer itself.
const HEAD: usize = 16 * 1024;

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// Nobody is there, or not in time.
    Silence,
    /// Somebody is there who says something else.
    Strange,
}

/// One question.
#[derive(Debug, Clone)]
pub struct Question {
    pub path: &'static str,
    /// What the strip is to do. Without it, it is only to say something.
    pub body: Option<String>,
    /// The most the answer can have.
    pub limit: usize,
    pub within: Duration,
}

/// The answer of the strip at `address` to `question`.
pub async fn ask(address: Address, question: Question) -> Result<Bytes, NoAnswer> {
    let within = question.within;
    timeout(within, exchange(&address, question))
        .await
        .unwrap_or(Err(NoAnswer::Silence))
}

async fn exchange(address: &Address, question: Question) -> Result<Bytes, NoAnswer> {
    let method = if question.body.is_some() {
        Method::POST
    } else {
        Method::GET
    };
    let request = Request::builder()
        .method(method)
        .uri(question.path)
        .header(HOST, address.to_string())
        .header(CONNECTION, "close")
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(question.body.unwrap_or_default())))
        .map_err(|_| NoAnswer::Strange)?;
    let (mut sender, connection) = http1::Builder::new()
        .max_buf_size(HEAD)
        .handshake(TokioIo::new(connect(address).await?))
        .await
        .map_err(|_| NoAnswer::Silence)?;
    let answer = async {
        let answer = sender.send_request(request).await;
        let answer = answer.map_err(|error| {
            if error.is_parse() {
                NoAnswer::Strange
            } else {
                NoAnswer::Silence
            }
        })?;
        if !answer.status().is_success() {
            return Err(NoAnswer::Strange);
        }
        let body = Limited::new(answer.into_body(), question.limit);
        // Too much of it, or it ends in the middle.
        let body = body.collect().await.map_err(|_| NoAnswer::Strange)?;
        Ok(body.to_bytes())
    };
    let mut answer = pin!(answer);
    tokio::select! {
        biased;
        answer = &mut answer => answer,
        // The connection has ended. What has come before is still there.
        _ = connection => answer.await,
    }
}

async fn connect(address: &Address) -> Result<TcpStream, NoAnswer> {
    let stream = TcpStream::connect((address.host(), address.port()))
        .await
        .map_err(|_| NoAnswer::Silence)?;
    // A command is small and is to go out at once.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// The connection on which a strip tells of every change.
pub struct Line(WebSocketStream<TcpStream>);

impl Line {
    /// Connect to the strip at `address`.
    pub async fn open(address: Address, within: Duration) -> Option<Box<Self>> {
        let config = WebSocketConfig {
            max_message_size: Some(REPORT),
            max_frame_size: Some(REPORT),
            ..WebSocketConfig::default()
        };
        let connecting = async {
            let stream = connect(&address).await.ok()?;
            let url = format!("ws://{address}/ws");
            tokio_tungstenite::client_async_with_config(url, stream, Some(config))
                .await
                .ok()
        };
        let (stream, _) = timeout(within, connecting).await.ok()??;
        Some(Box::new(Self(stream)))
    }

    /// The next thing the strip says. `None` if it has gone.
    pub async fn next(&mut self) -> Option<Bytes> {
        match self.0.next().await?.ok()? {
            Message::Text(text) => Some(Bytes::from(text)),
            Message::Close(_) => None,
            // Something for others. It is there all the same.
            _ => Some(Bytes::new()),
        }
    }

    /// Ask the strip how it is. Returns whether the question has gone out.
    pub async fn ask(&mut self, within: Duration) -> bool {
        let question = Message::Text(r#"{"v":true}"#.to_owned());
        matches!(timeout(within, self.0.send(question)).await, Ok(Ok(())))
    }
}

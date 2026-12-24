// SPDX-License-Identifier: Apache-2.0
//! One question to a controller and its answer, over HTTP.
//!
//! All of it has a time, and the answer a size. Nothing here starts a task:
//! whoever drops the future has closed the connection. The question has the
//! password in it, so no error says what was asked.

use super::config::{Address, Password};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{CONNECTION, HOST};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout_at};

/// The most a controller says at once. 40 programmes for 200 stations are
/// about a quarter of it.
const MOST: usize = 256 * 1024;

/// The most there can be before the answer itself.
const HEAD: usize = 16 * 1024;

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// No connection was made: nobody has heard the question.
    Away,
    /// Somebody may have heard it, and has not answered, or not in time.
    Silence,
    /// Somebody is there who says something else.
    Strange,
    /// It wants a password, or another one.
    Password,
}

/// What the controller says at `path` with these `fields`, `sid=0&en=0` say.
pub async fn ask(
    address: &Address,
    password: Option<&Password>,
    path: &str,
    fields: &str,
    within: Duration,
) -> Result<Value, NoAnswer> {
    let mut target = path.to_owned();
    let password = password.map(|password| format!("pw={}", password.sent()));
    let fields = Some(fields.to_owned()).filter(|fields| !fields.is_empty());
    for (field, mark) in password.into_iter().chain(fields).zip(['?', '&']) {
        target.push(mark);
        target.push_str(&field);
    }
    let end = Instant::now() + within;
    let stream = TcpStream::connect((address.host(), address.port()));
    let stream = timeout_at(end, stream).await;
    let stream = stream.map_err(|_| NoAnswer::Away)?;
    let stream = stream.map_err(|_| NoAnswer::Away)?;
    let said = timeout_at(end, exchange(stream, address, &target));
    let said = said.await.unwrap_or(Err(NoAnswer::Silence))?;
    // A name can have a letter in it that is not in UTF-8. The rest is right.
    let said = String::from_utf8_lossy(&said);
    let said: Value = serde_json::from_str(&said).map_err(|_| NoAnswer::Strange)?;
    if result(&said) == Some(UNAUTHORIZED) {
        return Err(NoAnswer::Password);
    }
    Ok(said)
}

/// What came of a command, by the numbers in the documentation.
pub const DONE: i64 = 1;
const UNAUTHORIZED: i64 = 2;
pub const NOT_PERMITTED: i64 = 48;

/// The number in an answer to a command.
pub fn result(said: &Value) -> Option<i64> {
    said.get("result")?.as_i64()
}

async fn exchange(stream: TcpStream, address: &Address, target: &str) -> Result<Bytes, NoAnswer> {
    let request = Request::builder()
        .uri(target)
        .header(HOST, address.to_string())
        .header(CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|_| NoAnswer::Strange)?;
    let (mut sender, connection) = http1::Builder::new()
        .max_buf_size(HEAD)
        .handshake(TokioIo::new(stream))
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
        match answer.status().as_u16() {
            200..=299 => {}
            401 => return Err(NoAnswer::Password),
            _ => return Err(NoAnswer::Strange),
        }
        let body = Limited::new(answer.into_body(), MOST).collect().await;
        // Too much of it, or it ends in the middle.
        Ok(body.map_err(|_| NoAnswer::Strange)?.to_bytes())
    };
    let mut answer = pin!(answer);
    tokio::select! {
        biased;
        answer = &mut answer => answer,
        // The connection has ended. What has come before is still there.
        _ = connection => answer.await,
    }
}

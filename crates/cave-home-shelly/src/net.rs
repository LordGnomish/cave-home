// SPDX-License-Identifier: Apache-2.0
//! The way to a device through the network of the house: one connection, and
//! one question with its answer over HTTP.
//!
//! Every step has a time and every answer a size. Nothing here starts a task:
//! whoever drops one of these futures has closed the connection.

use crate::{Address, Password};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{AUTHORIZATION, CONNECTION, HOST};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::fmt::Write;
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;

/// The most a device says at once. The settings of the largest one, with four
/// channels, are a tenth of that.
pub const MOST: usize = 256 * 1024;

/// The most there can be before the answer itself.
const HEAD: usize = 16 * 1024;

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// Nobody is there, or not in time.
    Silence,
    /// Somebody is there who says something else.
    Strange,
    /// It wants a password, or another one.
    Password,
    /// It has understood, and does not do it.
    Refused,
}

/// Connect to the device at `address`.
pub async fn connect(address: &Address) -> Result<TcpStream, NoAnswer> {
    let stream = TcpStream::connect((address.host(), address.port()))
        .await
        .map_err(|_| NoAnswer::Silence)?;
    // A command is small and is to go out at once.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// What the device at `address` says at `path`, a path with the parameters
/// behind it.
pub async fn ask(
    address: &Address,
    path: &str,
    password: Option<&Password>,
    within: Duration,
) -> Result<Value, NoAnswer> {
    let said = timeout(within, exchange(address, path, password))
        .await
        .unwrap_or(Err(NoAnswer::Silence))?;
    let said: Value = serde_json::from_slice(&said).map_err(|_| NoAnswer::Strange)?;
    if said.is_object() {
        Ok(said)
    } else {
        Err(NoAnswer::Strange)
    }
}

async fn exchange(
    address: &Address,
    path: &str,
    password: Option<&Password>,
) -> Result<Bytes, NoAnswer> {
    let mut request = Request::builder()
        .uri(path)
        .header(HOST, address.to_string())
        .header(CONNECTION, "close");
    if let Some(Password { user, secret }) = password {
        let both = STANDARD.encode(format!("{user}:{secret}"));
        request = request.header(AUTHORIZATION, format!("Basic {both}"));
    }
    let request = request
        .body(Empty::<Bytes>::new())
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
        match answer.status().as_u16() {
            200..=299 => {}
            401 => return Err(NoAnswer::Password),
            400..=499 => return Err(NoAnswer::Refused),
            _ => return Err(NoAnswer::Strange),
        }
        let body = Limited::new(answer.into_body(), MOST);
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

/// `value` as a parameter in a path.
pub fn escaped(value: &str) -> String {
    let mut text = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            // Writing into a text does not fail.
            let _ = write!(text, "%{byte:02X}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::escaped;

    #[test]
    fn a_parameter_is_one_whatever_is_in_it() {
        assert_eq!(escaped("20.5"), "20.5");
        assert_eq!(escaped("a&b=c ü"), "a%26b%3Dc%20%C3%BC");
    }
}

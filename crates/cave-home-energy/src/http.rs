// SPDX-License-Identifier: Apache-2.0
//! One question to a device over HTTP, and its answer.
//!
//! Every question has a time and every answer a size. Nothing here starts a
//! task: whoever drops the future has closed the connection.

use crate::Address;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cave_home_hub::ControlError;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use std::fmt;
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;

/// The most there can be before the answer itself.
const HEAD: usize = 16 * 1024;

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// Nobody is there, or not in time.
    Silence,
    /// Somebody is there who says something else, or too much.
    Strange,
    /// The device wants another name or password.
    Locked,
    /// The device does not do it.
    Refused,
}

/// What somebody is told who wanted to set something.
impl From<NoAnswer> for ControlError {
    fn from(why: NoAnswer) -> Self {
        match why {
            NoAnswer::Silence => Self::Unreachable("check that it has power".to_owned()),
            NoAnswer::Locked => Self::Unsuitable("it wants another password".to_owned()),
            NoAnswer::Strange | NoAnswer::Refused => {
                Self::Unsuitable("it did not take this value".to_owned())
            }
        }
    }
}

/// The name and the password for the page of a device.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub name: String,
    pub password: String,
}

/// Without the password.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// One question.
#[derive(Debug, Clone, Default)]
pub struct Question {
    /// `/api/state` say.
    pub path: String,
    /// Whether the device is to do something, not only to say something.
    pub is_order: bool,
    /// What is sent along with an order, as the fields of a form.
    pub form: String,
    pub login: Option<Login>,
    /// The most bytes the answer can have.
    pub limit: usize,
}

/// The answer of the device at `address` to `question`.
///
/// # Errors
/// There is none that can be used within the time `within`.
pub async fn ask(
    address: &Address,
    question: Question,
    within: Duration,
) -> Result<Bytes, NoAnswer> {
    timeout(within, exchange(address, question))
        .await
        .unwrap_or(Err(NoAnswer::Silence))
}

async fn exchange(address: &Address, question: Question) -> Result<Bytes, NoAnswer> {
    let method = if question.is_order {
        Method::POST
    } else {
        Method::GET
    };
    let mut request = Request::builder()
        .method(method)
        .uri(question.path)
        .header(HOST, address.to_string())
        .header(CONNECTION, "close");
    if !question.form.is_empty() {
        request = request.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
    }
    if let Some(Login { name, password }) = question.login {
        let login = STANDARD.encode(format!("{name}:{password}"));
        request = request.header(AUTHORIZATION, format!("Basic {login}"));
    }
    let request = request
        .body(Full::new(Bytes::from(question.form)))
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
        match answer.status() {
            status if status.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(NoAnswer::Locked),
            status if status.is_client_error() => return Err(NoAnswer::Refused),
            _ => return Err(NoAnswer::Strange),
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

/// A connection to `address`. It has no time of its own.
///
/// # Errors
/// [`NoAnswer::Silence`]
pub async fn connect(address: &Address) -> Result<TcpStream, NoAnswer> {
    let stream = TcpStream::connect((address.host(), address.port()))
        .await
        .map_err(|_| NoAnswer::Silence)?;
    // A question is small and is to go out at once.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

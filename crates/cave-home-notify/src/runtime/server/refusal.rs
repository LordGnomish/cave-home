// SPDX-License-Identifier: Apache-2.0
//! The answer to a request that cannot be done, in the form ntfy has for it:
//! the numbers are its own, and apps go by them.

use super::reply::{Reply, json};
use hyper::StatusCode;
use hyper::header::{HeaderValue, RETRY_AFTER};
use serde_json::json;

/// Why a request was not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    status: StatusCode,
    code: u32,
    text: String,
    /// After how many seconds it can be tried again.
    wait: Option<u64>,
}

impl Refusal {
    fn new(status: StatusCode, code: u32, text: impl Into<String>) -> Self {
        Self {
            status,
            code,
            text: text.into(),
            wait: None,
        }
    }

    /// Something is wrong with the request.
    pub fn bad(code: u32, text: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, text)
    }

    /// There has been too much of something.
    pub fn too_many(code: u32, text: &str, wait: Option<u64>) -> Self {
        Self {
            wait,
            ..Self::new(StatusCode::TOO_MANY_REQUESTS, code, text)
        }
    }

    pub fn too_long() -> Self {
        Self::bad(40014, "the message is longer than 4096 bytes, or a file")
    }

    pub fn too_large() -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, 41303, "this is too much")
    }

    pub fn too_slow() -> Self {
        Self::new(StatusCode::REQUEST_TIMEOUT, 40000, "the request has no end")
    }

    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, 40401, "there is nothing here")
    }

    /// The topic would have the name of a page.
    pub fn page() -> Self {
        Self::bad(40010, "a topic cannot have this name")
    }

    /// Name, password or token are wrong.
    pub fn wrong_sign_in() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, 40101, "the sign-in is not right")
    }

    /// This account may not, or somebody has to sign in first.
    pub fn forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            40301,
            "not allowed with this sign-in",
        )
    }

    pub fn broken() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            50001,
            "the hub has a problem",
        )
    }

    pub fn stopping() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            50301,
            "the hub is stopping",
        )
    }

    pub fn reply(self) -> Reply {
        let body = json!({
            "code": self.code,
            "http": self.status.as_u16(),
            "error": self.text,
        });
        let mut reply = json(&body);
        *reply.status_mut() = self.status;
        if let Some(wait) = self.wait {
            reply
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(wait));
        }
        reply
    }
}

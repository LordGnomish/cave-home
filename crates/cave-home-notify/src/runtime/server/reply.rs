// SPDX-License-Identifier: Apache-2.0
//! Answers to requests.

use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::Bytes;
use hyper::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CONTENT_TYPE, HeaderValue};
use hyper::{Response, StatusCode};
use serde::Serialize;
use std::convert::Infallible;

pub type Body = UnsyncBoxBody<Bytes, Infallible>;
pub type Reply = Response<Body>;

/// A good answer of the kind `kind` with `body`.
///
/// Every page may read it, as with ntfy: who somebody is stands in the
/// request, and never in something a browser sends along by itself.
pub fn good(kind: &'static str, body: Body) -> Reply {
    let mut reply = Response::new(body);
    let headers = reply.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    reply
}

/// `value` as one line of JSON.
pub fn json(value: &impl Serialize) -> Reply {
    match serde_json::to_string(value) {
        Ok(mut text) => {
            text.push('\n');
            let body = Full::new(Bytes::from(text)).boxed_unsync();
            good("application/json", body)
        }
        Err(_) => {
            let mut reply = Response::new(empty());
            *reply.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            reply
        }
    }
}

pub fn empty() -> Body {
    Empty::new().boxed_unsync()
}

// SPDX-License-Identifier: Apache-2.0
//! What the port answers with.

use super::guests::Guest;
use super::limits::TIME_TO_COME_AGAIN;
use super::watch::Watch;
use super::who::Refusal;
use crate::apirest;
use crate::http::HttpResponse;
use hyper::body::{Body, Bytes, Frame, SizeHint};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER};
use hyper::{Response, StatusCode};
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

pub type Answer = Response<Content>;

/// The body of an answer.
pub enum Content {
    /// All of it is there.
    Whole(Bytes),
    /// It goes on for as long as somebody watches.
    Watch(Watch),
}

impl Body for Content {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let next = match &mut *self {
            Self::Whole(bytes) => {
                Poll::Ready(Some(std::mem::take(bytes)).filter(|all| !all.is_empty()))
            }
            Self::Watch(watch) => watch.poll_next(context),
        };
        next.map(|next| next.map(|bytes| Ok(Frame::data(bytes))))
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, Self::Whole(content) if content.is_empty())
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Whole(content) => {
                SizeHint::with_exact(content.len().try_into().unwrap_or(u64::MAX))
            }
            Self::Watch(_) => SizeHint::default(),
        }
    }
}

/// An answer that goes on with the events of `watch`.
pub fn goes_on(watch: Watch) -> Answer {
    let mut answer = Response::new(Content::Watch(watch));
    let headers = answer.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    answer
}

/// Bytes that are counted until the system has taken them.
struct Counted {
    bytes: Vec<u8>,
    _counts: Guest,
}

impl AsRef<[u8]> for Counted {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// `bytes`, which count as `guest` for as long as they are there.
pub fn counted(bytes: Vec<u8>, guest: Option<Guest>) -> Bytes {
    match guest {
        Some(guest) => Bytes::from_owner(Counted {
            bytes,
            _counts: guest,
        }),
        None => bytes.into(),
    }
}

/// `response` as an answer whose bytes count as `guest`.
pub fn answer(response: HttpResponse, guest: Option<Guest>) -> Answer {
    let mut answer = Response::new(Content::Whole(counted(response.body, guest)));
    let status = StatusCode::from_u16(response.status);
    *answer.status_mut() = status.unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in &response.headers {
        let name = HeaderName::from_bytes(name.as_bytes());
        if let (Ok(name), Ok(value)) = (name, HeaderValue::from_str(value)) {
            answer.headers_mut().append(name, value);
        }
    }
    answer
}

impl From<Refusal> for Answer {
    fn from(refusal: Refusal) -> Self {
        let Refusal { status, why } = refusal;
        // Before anything else `kubectl` asks which kinds of objects there are.
        // What it hears then it shows only if it is this code and nothing but
        // the sentence (`NewGenericServerResponse`,
        // `staging/src/k8s.io/apimachinery/pkg/api/errors/errors.go`, release
        // 1.36). The other refusals are about objects, and there it reads them
        // from a `Status`.
        let response = if status == StatusCode::FORBIDDEN {
            HttpResponse::text(status.as_u16(), why)
        } else {
            apirest::refusal(status.as_u16(), &why)
        };
        let mut answer = answer(response, None);
        if status == StatusCode::TOO_MANY_REQUESTS {
            let seconds = HeaderValue::from(TIME_TO_COME_AGAIN.as_secs());
            answer.headers_mut().insert(RETRY_AFTER, seconds);
        }
        answer
    }
}

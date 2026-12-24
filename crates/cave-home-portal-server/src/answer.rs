// SPDX-License-Identifier: Apache-2.0
//! What the Portal answers with.

use crate::events::Events;
use crate::message::Message;
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{self, EVENT_HEADERS, File, Header, PAGE_HEADERS};
use hyper::body::{Body, Bytes, Frame, SizeHint};
use hyper::header::{CACHE_CONTROL, CONNECTION, HeaderValue, LOCATION, SET_COOKIE};
use hyper::{Response, StatusCode};
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

/// The answer to a request.
pub type Answer = Response<Content>;

/// The body of an answer.
pub enum Content {
    /// All of it is there.
    Whole(Bytes),
    /// It goes on for as long as the page is open.
    Events(Box<Events>),
}

impl Body for Content {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let next = match &mut *self {
            Self::Whole(bytes) => Some(std::mem::take(bytes)).filter(|all| !all.is_empty()),
            Self::Events(events) => ready!(events.poll_next(context)).map(Bytes::from),
        };
        Poll::Ready(next.map(|bytes| Ok(Frame::data(bytes))))
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, Self::Whole(content) if content.is_empty())
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Whole(content) => {
                SizeHint::with_exact(content.len().try_into().unwrap_or(u64::MAX))
            }
            Self::Events(_) => SizeHint::default(),
        }
    }
}

/// An answer with these headers.
fn with(status: StatusCode, headers: &[Header], content: Content) -> Answer {
    let mut answer = Response::new(content);
    *answer.status_mut() = status;
    for (name, value) in headers {
        answer
            .headers_mut()
            .insert(*name, HeaderValue::from_static(value));
    }
    answer
}

/// A page.
pub fn page(status: StatusCode, html: String) -> Answer {
    with(status, PAGE_HEADERS, Content::Whole(html.into()))
}

/// The page about a problem, with the status it is sent with.
pub fn problem(problem: Problem, html: String) -> Answer {
    let status = StatusCode::from_u16(problem.status());
    page(status.unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), html)
}

/// A file of the pages.
pub fn file(file: File) -> Answer {
    let headers = file.headers();
    let content = Content::Whole(file.body.into_owned().into());
    with(StatusCode::OK, &headers, content)
}

/// A file that is no text, and may be another one tomorrow.
pub fn bytes(kind: &'static str, content: Vec<u8>) -> Answer {
    let headers = [
        ("Content-Type", kind),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
    ];
    with(StatusCode::OK, &headers, Content::Whole(content.into()))
}

/// The stream of an open page, `None` for its headers alone.
pub fn events(events: Option<Events>) -> Answer {
    let content = events.map_or_else(nothing_in_it, |events| Content::Events(Box::new(events)));
    with(StatusCode::OK, EVENT_HEADERS, content)
}

const fn nothing_in_it() -> Content {
    Content::Whole(Bytes::new())
}

/// Nothing but a status, for what is no request of a browser.
pub fn nothing(status: StatusCode) -> Answer {
    with(status, &[], nothing_in_it())
}

/// Send the browser to the page at `address`, one of
/// [`serving`](cave_home_portal::serving). All of them are fit for a header.
pub fn see_other(address: &str) -> Answer {
    let mut answer = nothing(StatusCode::SEE_OTHER);
    let headers = answer.headers_mut();
    let address = HeaderValue::from_str(address);
    let home = HeaderValue::from_static(serving::HOME);
    headers.insert(LOCATION, address.unwrap_or(home));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    answer
}

/// `answer`, and the connection ends with it.
pub fn last(mut answer: Answer) -> Answer {
    let close = HeaderValue::from_static("close");
    answer.headers_mut().insert(CONNECTION, close);
    answer
}

/// `answer`, and with it `cookie` for the browser. It may have another one with
/// another name already.
pub fn with_cookie(mut answer: Answer, cookie: &str) -> Answer {
    if let Ok(cookie) = HeaderValue::from_str(cookie) {
        answer.headers_mut().append(SET_COOKIE, cookie);
    }
    answer
}

/// Back to the page for signing in, which has a `message`. The connection ends
/// with that. One that brings a password behind the other would have a place
/// among those who wait for as long as they last.
pub fn sign_in_once_more(message: Message) -> Answer {
    let cookie = message.cookie(serving::SIGN_IN);
    last(with_cookie(see_other(serving::SIGN_IN), &cookie))
}

// SPDX-License-Identifier: Apache-2.0
//! What the Portal answers with.

use cave_home_portal::page::Problem;
use cave_home_portal::serving::{File, Header, PAGE_HEADERS};
use hyper::body::{Body, Bytes, Frame, SizeHint};
use hyper::header::{CACHE_CONTROL, HeaderValue, LOCATION, SET_COOKIE};
use hyper::{Response, StatusCode};
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

/// The answer to a request.
pub type Answer = Response<Content>;

/// The body of an answer.
pub struct Content(Bytes);

impl Body for Content {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let whole = std::mem::take(&mut self.0);
        Poll::Ready((!whole.is_empty()).then(|| Ok(Frame::data(whole))))
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.0.len().try_into().unwrap_or(u64::MAX))
    }
}

/// An answer with these headers.
fn with(status: StatusCode, headers: &[Header], content: impl Into<Bytes>) -> Answer {
    let mut answer = Response::new(Content(content.into()));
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
    with(status, PAGE_HEADERS, html)
}

/// The page about a problem, with the status it is sent with.
pub fn problem(problem: Problem, html: String) -> Answer {
    let status = StatusCode::from_u16(problem.status());
    page(status.unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), html)
}

/// A file of the pages.
pub fn file(file: File) -> Answer {
    let headers = file.headers();
    with(StatusCode::OK, &headers, file.body.into_owned())
}

/// Nothing but a status, for what is no request of a browser.
pub fn nothing(status: StatusCode) -> Answer {
    with(status, &[], Bytes::new())
}

/// Send the browser to the page at `address`.
pub fn see_other(address: &'static str) -> Answer {
    let mut answer = nothing(StatusCode::SEE_OTHER);
    let headers = answer.headers_mut();
    headers.insert(LOCATION, HeaderValue::from_static(address));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    answer
}

/// `answer`, and with it `cookie` for the browser.
pub fn with_cookie(mut answer: Answer, cookie: &str) -> Answer {
    if let Ok(cookie) = HeaderValue::from_str(cookie) {
        answer.headers_mut().insert(SET_COOKIE, cookie);
    }
    answer
}

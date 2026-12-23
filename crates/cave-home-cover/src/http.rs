// SPDX-License-Identifier: Apache-2.0
//! One question to a device in the house, and its answer.
//!
//! No question goes through a proxy or follows a redirect, none waits without
//! a limit, and no answer is longer than whoever asks allows. What went wrong
//! is told without the address that was asked: there can be a key in it.

use reqwest::{Client, ClientBuilder, RequestBuilder};
use std::error::Error as _;
use std::time::Duration;

/// How long a device has to take a connection.
const CONNECT: Duration = Duration::from_secs(5);

/// What a device has answered.
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoAnswer {
    /// Nobody is there, or not in time.
    Silence(String),
    /// It is longer than it may be.
    TooLong,
}

/// A client for one device in the house, which has so long for an answer. What
/// it has not taken `within` that time is given up by the system as well, and
/// does not arrive when nobody counts on it any more.
pub fn client(within: Duration) -> ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT)
        .tcp_user_timeout(within)
}

/// Ask, and read all of an answer of at most `most` bytes. All of it has to be
/// there `within` this time.
pub async fn ask(
    question: RequestBuilder,
    within: Duration,
    most: usize,
) -> Result<Answer, NoAnswer> {
    let mut answer = question
        .timeout(within)
        .send()
        .await
        .map_err(|error| silence(&error))?;
    let status = answer.status().as_u16();
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|error| silence(&error))? {
        if body.len() + part.len() > most {
            return Err(NoAnswer::TooLong);
        }
        body.extend_from_slice(&part);
    }
    Ok(Answer { status, body })
}

/// Why, with everything behind it but the address.
fn silence(error: &reqwest::Error) -> NoAnswer {
    let mut words = if error.is_timeout() {
        "not in time".to_owned()
    } else {
        "no connection".to_owned()
    };
    let mut cause = error.source();
    while let Some(error) = cause {
        words = format!("{words}: {error}");
        cause = error.source();
    }
    NoAnswer::Silence(words)
}

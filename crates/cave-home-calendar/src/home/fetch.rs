// SPDX-License-Identifier: Apache-2.0
//! Asks a server for a calendar.
//!
//! It says what it has already (`ETag` and `Last-Modified`, RFC 9110, section
//! 13), so that a server sends a calendar only when it is another one. Nobody
//! waits longer than a minute for it, and nobody takes more than
//! [`MAX_BYTES`]. What went wrong is told without the address.

use super::address::{self, Address};
use crate::feed::MAX_BYTES;
use reqwest::header::{
    ACCEPT, ETAG, HeaderMap, HeaderName, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, LOCATION,
    RETRY_AFTER,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

/// How long a connection may take, and the whole answer.
const CONNECT: Duration = Duration::from_secs(10);
const WHOLE: Duration = Duration::from_secs(60);

/// How often a server can send the home on to another address.
const MOST_WAYS: usize = 5;

/// The longest mark that is kept and sent back, and the longest address that a
/// server can send the home on to.
const LONGEST_MARK: usize = 1024;
const LONGEST_WAY: usize = 8 * 1024;

/// What a server has said about the calendar it has sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks {
    pub etag: Option<String>,
    pub modified: Option<String>,
}

/// The answer of a server.
#[derive(Debug)]
pub enum Answer {
    /// Nothing has changed.
    Same,
    New {
        bytes: Vec<u8>,
        marks: Marks,
    },
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Trouble {
    #[error("it does not answer")]
    Slow,
    #[error("it cannot be reached")]
    Unreachable,
    #[error("it wants to know who asks — check the address, the name and the password")]
    SignIn,
    #[error("there is no calendar at its address")]
    Gone,
    #[error("it has asked for a pause")]
    Pause,
    #[error("it answers with an error ({0})")]
    Status(u16),
    #[error("it sends your home on to an address without protection")]
    Unprotected,
    #[error("it sends your home on and on")]
    Around,
    #[error("it sends more than {} megabytes", MAX_BYTES / 1024 / 1024)]
    TooLong,
    #[error("it stops in the middle")]
    Stops,
    #[error("your home cannot ask for it")]
    NoClient,
}

/// A [`Trouble`], and how long the server wants to be left alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub trouble: Trouble,
    pub wait: Option<Duration>,
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        Self {
            trouble,
            wait: None,
        }
    }
}

/// What asks. It follows nobody by itself, and says nothing but the name of the
/// program about the home.
pub fn client() -> Result<Client, Trouble> {
    let client = Client::builder()
        .user_agent("cave-home")
        .connect_timeout(CONNECT)
        .timeout(WHOLE)
        .redirect(Policy::none())
        .referer(false)
        .build();
    client.map_err(|_| Trouble::NoClient)
}

/// Asks for the calendar at `address`, of which the home has the one with
/// `marks`.
pub async fn fetch(client: &Client, address: &Address, marks: &Marks) -> Result<Answer, Failure> {
    let asked = tokio::time::timeout(WHOLE, ask(client, address, marks)).await;
    asked.unwrap_or_else(|_| Err(Trouble::Slow.into()))
}

async fn ask(client: &Client, address: &Address, marks: &Marks) -> Result<Answer, Failure> {
    let mut url = address.url().clone();
    for _ in 0..=MOST_WAYS {
        let answer = once(client, address, url.clone(), marks).await?;
        let status = answer.status();
        if status == StatusCode::NOT_MODIFIED {
            return Ok(Answer::Same);
        }
        if status.is_redirection() {
            let location = header(answer.headers(), &LOCATION, LONGEST_WAY).ok_or(Trouble::Gone)?;
            url = address::next(&url, &location).ok_or(Trouble::Unprotected)?;
            continue;
        }
        if status != StatusCode::OK {
            return Err(refused(&answer));
        }
        let marks = Marks {
            etag: header(answer.headers(), &ETAG, LONGEST_MARK),
            modified: header(answer.headers(), &LAST_MODIFIED, LONGEST_MARK),
        };
        let bytes = body(answer).await?;
        return Ok(Answer::New { bytes, marks });
    }
    Err(Trouble::Around.into())
}

async fn once(
    client: &Client,
    address: &Address,
    url: Url,
    marks: &Marks,
) -> Result<Response, Trouble> {
    let mut request = client
        .get(url.clone())
        .header(ACCEPT, "text/calendar, */*;q=0.5");
    if let Some((name, password)) = address.sign_in(&url) {
        request = request.basic_auth(name, Some(password));
    }
    if let Some(etag) = &marks.etag {
        request = request.header(IF_NONE_MATCH, etag);
    }
    if let Some(modified) = &marks.modified {
        request = request.header(IF_MODIFIED_SINCE, modified);
    }
    // The error of the library names the address.
    request.send().await.map_err(|error| trouble(&error))
}

fn trouble(error: &reqwest::Error) -> Trouble {
    if error.is_timeout() {
        Trouble::Slow
    } else {
        Trouble::Unreachable
    }
}

fn header(headers: &HeaderMap, name: &HeaderName, longest: usize) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?;
    (value.len() <= longest).then(|| value.to_owned())
}

fn refused(answer: &Response) -> Failure {
    let trouble = match answer.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Trouble::SignIn,
        StatusCode::NOT_FOUND | StatusCode::GONE => Trouble::Gone,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Trouble::Pause,
        status => Trouble::Status(status.as_u16()),
    };
    let wait = header(answer.headers(), &RETRY_AFTER, LONGEST_MARK);
    Failure {
        trouble,
        wait: wait.and_then(|wait| pause(&wait, OffsetDateTime::now_utc())),
    }
}

/// `Retry-After`: a number of seconds, or a moment.
fn pause(text: &str, now: OffsetDateTime) -> Option<Duration> {
    let text = text.trim();
    if let Ok(seconds) = text.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let moment = OffsetDateTime::parse(text, &Rfc2822).ok()?;
    Duration::try_from(moment - now).ok()
}

async fn body(mut answer: Response) -> Result<Vec<u8>, Trouble> {
    let most = u64::try_from(MAX_BYTES).unwrap_or(u64::MAX);
    if answer.content_length().is_some_and(|length| length > most) {
        return Err(Trouble::TooLong);
    }
    let mut bytes = Vec::new();
    loop {
        match answer.chunk().await {
            Ok(Some(chunk)) if bytes.len() + chunk.len() > MAX_BYTES => {
                return Err(Trouble::TooLong);
            }
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) => return Ok(bytes),
            Err(error) if error.is_timeout() => return Err(Trouble::Slow),
            Err(_) => return Err(Trouble::Stops),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// An address can be longer than a mark.
    #[test]
    fn how_long_a_line_of_a_server_can_be() -> Result<(), Box<dyn std::error::Error>> {
        let mut headers = HeaderMap::new();
        for (length, is_way, is_mark) in
            [(900, true, true), (6000, true, false), (9000, false, false)]
        {
            let text = "a".repeat(length);
            headers.insert(LOCATION, text.parse()?);
            assert_eq!(header(&headers, &LOCATION, LONGEST_WAY).is_some(), is_way);
            assert_eq!(header(&headers, &LOCATION, LONGEST_MARK).is_some(), is_mark);
        }
        Ok(())
    }

    #[test]
    fn how_long_a_server_wants_to_be_left_alone() {
        let now = datetime!(2027-01-05 9:00 UTC);
        let seconds = |text| pause(text, now).map(|pause| pause.as_secs());
        assert_eq!(seconds("120"), Some(120));
        assert_eq!(seconds("Tue, 05 Jan 2027 09:01:30 GMT"), Some(90));
        assert_eq!(seconds("Tue, 05 Jan 2027 08:00:00 GMT"), None, "it is over");
        assert_eq!(seconds("later"), None);
    }
}

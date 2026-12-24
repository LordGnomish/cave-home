// SPDX-License-Identifier: Apache-2.0
//! The way to a Somfy box: questions over HTTPS with the token of the
//! developer mode.
//!
//! The paths are those of Somfy's description of the local API
//! (<https://github.com/Somfy-Developer/Somfy-TaHoma-Developer-Mode>). What the
//! box says when it does not want to answer is known from `pyoverkiz` (MIT,
//! `response_handler.py`; the release stands in `parity.manifest.toml`).

use super::said::{Device, Event, Setup};
use crate::http::{self, NoAnswer};
use cave_home_freeathome::AccessPointCertificate;
use cave_home_freeathome::tls::{Fingerprint, provider};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Client, RequestBuilder};
use rustls::ClientConfig;
use rustls::client::Resumption;
use serde_json::{Value, json};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// The port of the local API.
pub const PORT: u16 = 8443;

/// How long the box has for an answer.
const SHORT: Duration = Duration::from_secs(10);

/// How long it has for everything it knows, which is a large answer from a
/// small computer.
const LONG: Duration = Duration::from_secs(30);

/// The longest answer about everything. One device takes a few kilobytes.
const ALL: usize = 8 * 1024 * 1024;

/// The longest of all others.
const SOME: usize = 1024 * 1024;

/// How much of a sentence of the box is told.
const WORDS: usize = 200;

/// The token of the developer mode. Nobody reads it where it is printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// `None` if it cannot be one: it is empty, or has spaces or letters in it
    /// that no token has.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        let is_one = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic());
        is_one.then(|| Self(text.to_owned()))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// Why the box has not done what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// It does not answer.
    Silence(String),
    /// Somebody answers who does not speak as such a box does.
    Strange(String),
    /// It does not take the token.
    NotSignedIn,
    /// It has too much to do.
    Busy,
    /// It does not know whoever listens for news any more.
    NoListener,
    /// It says no, in these words.
    Refused(String),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Silence(why) => write!(f, "it does not answer ({why})"),
            Self::Strange(why) => write!(f, "its answer cannot be read ({why})"),
            Self::NotSignedIn => f.write_str("it does not take the token"),
            Self::Busy => f.write_str("it has too much to do at the moment"),
            Self::NoListener => f.write_str("it has forgotten that somebody listens"),
            Self::Refused(words) => write!(f, "it says no: {words}"),
        }
    }
}

/// The way to the box at one address, which has to have one certificate: the
/// one that is known, or the one that comes first.
pub struct Line {
    http: Client,
    base: String,
    token: Token,
    signature: HeaderValue,
    certificate: Arc<AccessPointCertificate>,
}

impl Line {
    /// # Errors
    /// The address or the token is none.
    pub fn new(
        host: &str,
        port: u16,
        token: &Token,
        known: Option<Fingerprint>,
    ) -> Result<Self, String> {
        let certificate = AccessPointCertificate::new(known);
        let mut settings = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(certificate.clone())
            .with_no_client_auth();
        // Every connection shows its certificate.
        settings.resumption = Resumption::disabled();
        let http = http::client(SHORT)
            .use_preconfigured_tls(settings)
            .build()
            .map_err(|error| error.without_url().to_string())?;
        let mut signature = HeaderValue::from_str(&format!("Bearer {}", token.0))
            .map_err(|_| "the token has something in it that no token has".to_owned())?;
        signature.set_sensitive(true);
        Ok(Self {
            http,
            base: format!("https://{host}:{port}/enduser-mobile-web/1/enduserAPI"),
            token: token.clone(),
            signature,
            certificate,
        })
    }

    /// The certificate of whoever has answered last.
    pub fn certificate(&self) -> Option<Fingerprint> {
        self.certificate.last()
    }

    /// Whether somebody else is at the address now.
    pub fn is_another(&self) -> bool {
        self.certificate.is_other()
    }

    /// The version of the API. This is the only question without the token, so
    /// that the token does not go to a printer whose address somebody has typed.
    pub async fn version(&self) -> Result<String, Failed> {
        let question = self.http.get(format!("{}/apiVersion", self.base));
        let said = self.exchange(question, SHORT, SOME).await?;
        let version = said["protocolVersion"].as_str().map(str::to_owned);
        version.ok_or_else(|| Failed::Strange("it says no version".to_owned()))
    }

    /// Everything the box knows.
    pub async fn setup(&self) -> Result<Setup, Failed> {
        let question = self.signed(self.http.get(format!("{}/setup", self.base)));
        let said = self.exchange(question, LONG, ALL).await?;
        Setup::read(&said).ok_or_else(|| Failed::Strange("it names no devices".to_owned()))
    }

    /// Have the box keep what happens for whoever has the id that comes back.
    pub async fn register(&self) -> Result<String, Failed> {
        let said = self.post("events/register", None).await?;
        id_in(&said["id"]).ok_or_else(|| Failed::Strange("it gives nobody a place".to_owned()))
    }

    /// What has happened since the last time. The box forgets it then.
    pub async fn news(&self, listener: &str) -> Result<Vec<Event>, Failed> {
        let said = self.post(&format!("events/{listener}/fetch"), None).await?;
        let events = said.as_array();
        let events = events.ok_or_else(|| Failed::Strange("its news are no list".to_owned()))?;
        Ok(events.iter().filter_map(Event::read).collect())
    }

    /// Nobody listens any more.
    pub async fn unregister(&self, listener: &str) -> Result<(), Failed> {
        let path = format!("events/{listener}/unregister");
        self.post(&path, None).await.map(drop)
    }

    /// Have `device` do `command`. Returns the id of what the box does then.
    pub async fn apply(
        &self,
        device: &Device,
        command: &str,
        parameters: &[Value],
    ) -> Result<String, Failed> {
        let order = json!({
            "label": "cave-home",
            "actions": [{
                "deviceURL": device.url,
                "commands": [{ "name": command, "parameters": parameters }],
            }],
        });
        let said = self.post("exec/apply", Some(&order)).await?;
        id_in(&said["execId"]).ok_or_else(|| Failed::Strange("it does not say what".to_owned()))
    }

    fn signed(&self, question: RequestBuilder) -> RequestBuilder {
        question.header(AUTHORIZATION, self.signature.clone())
    }

    async fn post(&self, path: &str, body: Option<&Value>) -> Result<Value, Failed> {
        let mut question = self.signed(self.http.post(format!("{}/{path}", self.base)));
        question = match body {
            Some(body) => question
                .header("content-type", "application/json")
                .body(body.to_string()),
            None => question.header("content-length", "0"),
        };
        self.exchange(question, SHORT, SOME).await
    }

    async fn exchange(
        &self,
        question: RequestBuilder,
        within: Duration,
        most: usize,
    ) -> Result<Value, Failed> {
        let answer = http::ask(question, within, most).await;
        let answer = answer.map_err(|why| match why {
            NoAnswer::Silence(why) => Failed::Silence(why),
            NoAnswer::TooLong => Failed::Strange("it is too long".to_owned()),
        })?;
        let said = serde_json::from_slice(&answer.body);
        if let 200..=299 = answer.status {
            if answer.body.is_empty() {
                return Ok(Value::Null);
            }
            return said.map_err(|_| Failed::Strange("it is no JSON".to_owned()));
        }
        if (500..=599).contains(&answer.status) && !matches!(said, Ok(Value::Object(_))) {
            // Something in the box has not come up yet.
            return Err(Failed::Silence(format!("number {}", answer.status)));
        }
        Err(refusal(
            answer.status,
            &said.unwrap_or_default(),
            &self.token,
        ))
    }
}

/// An id, which becomes a part of a path.
fn id_in(value: &Value) -> Option<String> {
    let id = value.as_str()?;
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    let is_one = (1..=100).contains(&id.len()) && id.bytes().all(is_plain);
    is_one.then(|| id.to_owned())
}

/// What an answer means that is none.
fn refusal(status: u16, said: &Value, token: &Token) -> Failed {
    let words = said["error"].as_str().unwrap_or_default();
    let small = words.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|one| small.contains(one));
    if has(&[
        "invalid token",
        "not such token",
        "missing authorization",
        "not authenticated",
        "bad credentials",
        "no such user account",
        "unknown user",
    ]) {
        return Failed::NotSignedIn;
    }
    let code = said["errorCode"].as_str().unwrap_or_default();
    let is_busy = matches!(code, "QUOTA_EXCEEDED" | "EXEC_QUEUE_FULL")
        || has(&["too many", "queue is full", "another action exists"]);
    if is_busy || matches!(status, 429 | 503) {
        return Failed::Busy;
    }
    if has(&["event listener"]) {
        return Failed::NoListener;
    }
    // "RESOURCE_ACCESS_DENIED" alone is about what was asked for.
    if code == "AUTHENTICATION_ERROR" || matches!(status, 401 | 403) {
        return Failed::NotSignedIn;
    }
    if words.is_empty() {
        return Failed::Refused(format!("number {status}"));
    }
    let words: String = words
        .replace(&token.0, "…")
        .chars()
        .filter(|letter| !letter.is_control())
        .take(WORDS)
        .collect();
    Failed::Refused(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn token() -> Result<Token, &'static str> {
        Token::new(" 0123example ").ok_or("no token")
    }

    #[test]
    fn a_token_is_one_word_and_is_not_printed() -> TestResult {
        for text in ["", "  ", "two words", "a\nb", "ü"] {
            assert_eq!(Token::new(text), None, "{text}");
        }
        assert_eq!(format!("{:?}", token()?), "Token(..)");
        Ok(())
    }

    /// The sentences are those that `pyoverkiz` tells apart.
    #[test]
    fn what_the_box_says_no_with_is_understood() -> TestResult {
        let denied = "RESOURCE_ACCESS_DENIED";
        for (status, code, words, expected) in [
            (401, denied, "Not authenticated", Failed::NotSignedIn),
            (
                401,
                denied,
                "Missing authorization token.",
                Failed::NotSignedIn,
            ),
            (
                400,
                "UNSPECIFIED_ERROR",
                "Invalid token : 0123example",
                Failed::NotSignedIn,
            ),
            (400, "X", "Not such token with UUID: 1", Failed::NotSignedIn),
            (
                401,
                "AUTHENTICATION_ERROR",
                "Bad credentials",
                Failed::NotSignedIn,
            ),
            (403, "", "", Failed::NotSignedIn),
            // The same code, and another reason.
            (401, denied, "too many concurrent requests", Failed::Busy),
            (
                401,
                "AUTHENTICATION_ERROR",
                "Too many requests, try again later : login with x",
                Failed::Busy,
            ),
            (
                400,
                "EXEC_QUEUE_FULL",
                "Execution queue is full on gateway: #1 (soft limit: 10)",
                Failed::Busy,
            ),
            (
                400,
                "DUPLICATE_FIELD_OR_VALUE",
                "Another action exists on the same device : rts://1/2",
                Failed::Busy,
            ),
            (503, "", "", Failed::Busy),
            (429, "", "", Failed::Busy),
            (
                400,
                "UNSPECIFIED_ERROR",
                "Invalid event listener id : 1",
                Failed::NoListener,
            ),
            (
                400,
                "UNSPECIFIED_ERROR",
                "No registered event listener.",
                Failed::NoListener,
            ),
            (
                400,
                "UNSUPPORTED_OPERATION",
                "No such command : fly",
                Failed::Refused("No such command : fly".to_owned()),
            ),
            (
                400,
                denied,
                "Access denied to gateway #1",
                Failed::Refused("Access denied to gateway #1".to_owned()),
            ),
            (400, "QUOTA_EXCEEDED", "Quota", Failed::Busy),
            (401, denied, "No such user account : x", Failed::NotSignedIn),
            (
                404,
                "NO_SUCH_DEVICE",
                "No such device : io://1/2",
                Failed::Refused("No such device : io://1/2".to_owned()),
            ),
            (500, "", "", Failed::Refused("number 500".to_owned())),
            (
                400,
                "",
                "0123example\n is odd",
                Failed::Refused("… is odd".to_owned()),
            ),
        ] {
            let said = json!({ "errorCode": code, "error": words });
            assert_eq!(refusal(status, &said, &token()?), expected, "{words}");
        }
        assert_eq!(
            refusal(404, &Value::Null, &token()?),
            Failed::Refused("number 404".to_owned())
        );
        Ok(())
    }

    #[test]
    fn an_id_is_a_part_of_a_path_and_no_path() {
        assert_eq!(id_in(&json!("ab-12")), Some("ab-12".to_owned()));
        for odd in [json!(""), json!("a/b"), json!("a?b"), json!(".."), json!(1)] {
            assert_eq!(id_in(&odd), None, "{odd}");
        }
    }
}

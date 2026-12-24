// SPDX-License-Identifier: Apache-2.0
//! Questions to the maker, with the right to ask them.

use super::budget::{self, Budget, Who};
use super::tokens::{Granted, Secret, Tokens};
use super::{MakerSettings, Servers};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, redirect};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// The answer about a heat pump has a few hundred kilobytes.
const LONGEST: usize = 8 * 1024 * 1024;

/// How long an answer may take. `PyViCare` waits as long.
const PATIENCE: Duration = Duration::from_secs(31);

/// So long before its end a token is renewed.
const EARLY: i64 = 60;

/// How long new tokens are waited for when the adapter is stopped. The program does
/// not wait for ten seconds.
const LAST_PATIENCE: Duration = Duration::from_secs(8);

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// Somebody has to sign in, for the first time or again.
    NotSignedIn,
    /// There are no questions left until then, in seconds since 1970.
    NoMoreUntil(i64),
    /// There are some, for what people want, and none for a look until then.
    Saving(i64),
    /// The maker does not answer, or says that it cannot at the moment.
    Away,
    /// The maker does not reach the device.
    DeviceAway,
    /// The maker has understood, and does not do it.
    Refused,
    /// The maker does not hand out tokens, for another reason than that they are
    /// over.
    NoTokens,
}

/// A client for one server each: no redirects, no proxy of the system, and only
/// so much time.
pub fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .redirect(redirect::Policy::none())
        .no_proxy()
        .timeout(PATIENCE)
        .user_agent("cave-home")
        .build()
}

/// The status and the text of an answer that is not too long.
pub async fn read(mut response: Response) -> Result<(StatusCode, Vec<u8>), Trouble> {
    let status = response.status();
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| Trouble::Away)? {
        if body.len() + part.len() > LONGEST {
            return Err(Trouble::Away);
        }
        body.extend_from_slice(&part);
    }
    Ok((status, body))
}

pub struct Api {
    http: Client,
    servers: Servers,
    client_id: String,
    file: PathBuf,
    tokens: Option<Tokens>,
    /// The refresh token that was in the file last. With another one somebody has
    /// signed in again, and this one is not read a second time: the maker may not
    /// take it any more.
    seen: Option<Secret>,
    /// New tokens on their way. The old ones may be worth nothing any more, so
    /// this comes to its end also if nobody waits for it.
    renewal: Option<JoinHandle<Result<Tokens, Trouble>>>,
    pub budget: Budget,
}

impl Api {
    pub fn new(http: Client, settings: &MakerSettings, folder: &Path) -> Self {
        let budget = Budget::open(
            folder.join(budget::FILE_NAME),
            settings.calls_in_ten_minutes,
            settings.calls_in_a_day,
        );
        Self {
            http,
            servers: settings.servers.clone(),
            client_id: settings.client_id.clone(),
            file: settings.tokens_in(folder),
            tokens: None,
            seen: None,
            renewal: None,
            budget,
        }
    }

    /// What the maker says at `path`.
    pub async fn get(&mut self, path: &str, who: Who, now: i64) -> Result<Json, Trouble> {
        self.ask(Method::GET, path, None, who, now).await
    }

    /// Tell the maker `body` at `path`: somebody waits for it.
    pub async fn post(&mut self, path: &str, body: &Json, now: i64) -> Result<Json, Trouble> {
        self.ask(Method::POST, path, Some(body), Who::Somebody, now)
            .await
    }

    async fn ask(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&Json>,
        who: Who,
        now: i64,
    ) -> Result<Json, Trouble> {
        let mut is_renewed = false;
        loop {
            let access = self.access(now, is_renewed).await?;
            self.budget.take(who, now).map_err(|until| {
                if self.budget.is_open_for_somebody(now) {
                    Trouble::Saving(until)
                } else {
                    Trouble::NoMoreUntil(until)
                }
            })?;
            let url = format!("{}{path}", self.servers.api);
            let mut request = self
                .http
                .request(method.clone(), url)
                .bearer_auth(access.show())
                .header("Accept", "application/json");
            if let Some(body) = body {
                request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string());
            }
            let (status, answer) = send(request).await?;
            let answer: Option<Json> = serde_json::from_slice(&answer).ok();
            let says = |name: &str| answer.as_ref().and_then(|answer| answer[name].as_str());
            let is_old =
                status == StatusCode::UNAUTHORIZED || says("error") == Some("EXPIRED TOKEN");
            if is_old && !is_renewed {
                is_renewed = true;
                continue;
            }
            if is_old {
                // It has just handed out a new one. Something is wrong there, and
                // not with the sign-in.
                return Err(Trouble::Away);
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let until = until(answer.as_ref(), now);
                self.budget.close(until);
                return Err(Trouble::NoMoreUntil(until));
            }
            if says("errorType") == Some("DEVICE_COMMUNICATION_ERROR") {
                return Err(Trouble::DeviceAway);
            }
            return match (status, answer) {
                (status, _) if status.is_server_error() => Err(Trouble::Away),
                (status, answer) if status.is_success() => Ok(answer.unwrap_or(Json::Null)),
                _ => Err(Trouble::Refused),
            };
        }
    }

    /// The token that goes with a question, a new one if it `has_to_be`.
    async fn access(&mut self, now: i64, has_to_be: bool) -> Result<Secret, Trouble> {
        if !self.file.exists() {
            // Somebody has signed out. If the same sign-in comes back, it counts.
            self.tokens = None;
            self.seen = None;
        }
        // Somebody may have signed in again, with another account perhaps: that
        // counts from now on.
        let saved = Tokens::read(&self.file, &self.client_id);
        if let Some(saved) = saved.filter(|saved| self.seen.as_ref() != Some(&saved.refresh)) {
            self.seen = Some(saved.refresh.clone());
            let is_known = self.tokens.as_ref() == Some(&saved);
            self.tokens = Some(saved);
            if !is_known {
                // New tokens for the old ones come to their end by themselves.
                self.renewal = None;
            }
        }
        let tokens = self.tokens.as_ref().ok_or(Trouble::NotSignedIn)?;
        // One for longer than a day is from before the clock was set.
        let is_good = (EARLY..=24 * 3600).contains(&tokens.until.saturating_sub(now));
        if is_good && !has_to_be {
            return Ok(tokens.access.clone());
        }
        let before = tokens.refresh.clone();
        if self.renewal.is_none() {
            let (http, url) = (self.http.clone(), self.servers.token.clone());
            let (client_id, file) = (self.client_id.clone(), self.file.clone());
            let (old, seen) = (before.clone(), self.seen.clone());
            self.renewal = Some(tokio::spawn(async move {
                let granted = renew(&http, &url, &client_id, old.clone(), now).await?;
                keep(&granted, &file, &[Some(old), seen]);
                Ok(granted)
            }));
        }
        let renewed = match &mut self.renewal {
            Some(renewal) => renewal.await.unwrap_or(Err(Trouble::Away)),
            None => Err(Trouble::Away),
        };
        self.renewal = None;
        match renewed {
            Ok(tokens) => {
                let access = tokens.access.clone();
                self.tokens = Some(tokens);
                Ok(access)
            }
            Err(Trouble::Refused) => {
                self.tokens = None;
                self.has_ended(&before);
                Err(Trouble::NotSignedIn)
            }
            Err(trouble) => Err(trouble),
        }
    }

    /// The maker does not take `dead` any more. That is in the file as well, for
    /// whoever looks there, if nobody has signed in again meanwhile.
    fn has_ended(&self, dead: &Secret) {
        let known = Tokens::read(&self.file, &self.client_id);
        // If the last ones could not be saved, there are older ones in the file.
        let is_mine =
            |known: &Tokens| known.refresh == *dead || Some(&known.refresh) == self.seen.as_ref();
        if let Some(mut tokens) = known.filter(is_mine) {
            tokens.has_ended = true;
            // Without it the maker is asked once more after the next start.
            let _ = tokens.write(&self.file);
        }
    }

    /// Nothing is asked any more. What is on its way comes to its end, if that does
    /// not take too long.
    pub async fn finish(&mut self) {
        // The file first: nobody knows how long the maker takes.
        self.budget.stop();
        if let Some(renewal) = self.renewal.take() {
            // It saves what it brings, also later, while the program still runs.
            if timeout(LAST_PATIENCE, renewal).await.is_err() {
                tracing::warn!(
                    target: super::super::LOG,
                    "the maker of your heat pump takes long to renew your sign-in, and your home \
                     stops now — if it is not signed in after its next start, sign in again with \
                     `sudo cave-home vicare sign-in`"
                );
            }
        }
    }
}

/// New tokens for the refresh token `old`.
async fn renew(
    http: &Client,
    url: &str,
    client_id: &str,
    old: Secret,
    now: i64,
) -> Result<Tokens, Trouble> {
    let form = [
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", old.show()),
    ];
    let granted = grant(http, url, &form).await?;
    Tokens::of(client_id, granted, Some(old), now).ok_or(Trouble::Away)
}

/// Have `tokens` in the file at `file`, if one of `mine` is in there.
fn keep(tokens: &Tokens, file: &Path, mine: &[Option<Secret>]) {
    // Somebody may have signed in again meanwhile. That counts.
    // Or somebody has signed out, and then there is none.
    let known = Tokens::read(file, &tokens.client_id);
    if known.is_some_and(|known| mine.contains(&Some(known.refresh))) {
        if let Err(error) = tokens.write(file) {
            tracing::error!(
                target: super::super::LOG,
                "the sign-in with the maker of your heat pump cannot be saved ({error}) — check the \
                 disk of your home, or you have to sign in again after the next start"
            );
        }
    }
}

/// Ask for tokens with `form`.
///
/// # Errors
/// [`Trouble::Refused`] if the maker says that this is not good for any, and
/// [`Trouble::Away`] for everything else.
pub async fn grant(http: &Client, url: &str, form: &[(&str, &str)]) -> Result<Granted, Trouble> {
    let (status, answer) = send(http.post(url).form(form)).await?;
    if status.is_success() {
        return serde_json::from_slice(&answer).map_err(|_| Trouble::Away);
    }
    // RFC 6749, 5.2. Whatever else is wrong passes, and is no reason for somebody
    // to sign in again.
    let answer: Option<Json> = serde_json::from_slice(&answer).ok();
    let error = answer.as_ref().and_then(|answer| answer["error"].as_str());
    let of_the_sign_in = ["invalid_grant", "invalid_client", "unauthorized_client"];
    let is_final = [StatusCode::BAD_REQUEST, StatusCode::UNAUTHORIZED].contains(&status)
        && error.is_some_and(|error| of_the_sign_in.contains(&error));
    Err(if is_final {
        Trouble::Refused
    } else if status.is_client_error() {
        Trouble::NoTokens
    } else {
        Trouble::Away
    })
}

/// Send `request`. What goes wrong is not looked at any closer: the text of
/// such an error has the address in it.
async fn send(request: RequestBuilder) -> Result<(StatusCode, Vec<u8>), Trouble> {
    let response = request.send().await.map_err(|_| Trouble::Away)?;
    read(response).await
}

/// When the maker answers again, by its answer to one question too many: at
/// least a minute from now, and at most a day.
fn until(answer: Option<&Json>, now: i64) -> i64 {
    let reset = answer.and_then(|answer| answer["extendedPayload"]["limitReset"].as_i64());
    // In milliseconds.
    let reset = reset.map_or(now + 10 * 60, |reset| reset / 1000);
    reset.clamp(now + 60, now + 24 * 3600)
}

#[cfg(test)]
mod tests {
    use super::until;
    use serde_json::json;

    #[test]
    fn the_maker_says_when_it_answers_again() {
        let now = 1_770_000_000;
        let at = |reset: serde_json::Value| {
            until(
                Some(&json!({ "extendedPayload": { "limitReset": reset } })),
                now,
            )
        };
        assert_eq!(at(json!((now + 500) * 1000)), now + 500);
        // In the past, in ten years, and not at all.
        assert_eq!(at(json!(5)), now + 60);
        assert_eq!(at(json!((now + 300_000_000) * 1000)), now + 86_400);
        assert_eq!(at(json!("soon")), now + 600);
        assert_eq!(until(None, now), now + 600);
    }
}

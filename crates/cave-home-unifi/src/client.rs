// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! The console client: login + authenticated request orchestration.
//!
//! [`ConsoleClient`] is the single object the three API surfaces are built on.
//! It owns the [`Console`] (where things are), the [`HttpTransport`] (how to
//! reach them), the [`Credentials`] and the live [`Session`], and it provides:
//!
//! - [`ConsoleClient::login`] — perform the login POST (or, for an API key,
//!   prime the session), capturing the cookie + CSRF.
//! - [`ConsoleClient::send`] — authorize a request from the session, execute
//!   it, time it into [`Metrics`], and on a `401` **transparently re-login once
//!   and retry** (a UniFi session cookie expires silently; this is the single
//!   place that recovery lives so no API call has to think about it).
//! - [`ConsoleClient::get_json`] / [`ConsoleClient::post_json`] — typed JSON
//!   convenience wrappers.
//!
//! Non-2xx responses are classified through [`UnifiError::from_status`], with a
//! best-effort human message lifted from the body (`meta.msg`, `error`, or
//! `message`). The Network application's `{meta:{rc,msg}, data}` envelope is
//! handled one layer up in [`crate::network`], because Protect and Access do not
//! use it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::auth::{Credentials, Session};
use crate::console::{Console, ConsoleKind};
use crate::error::{Result, UnifiError, reason};
use crate::metrics::Metrics;
use crate::transport::{HttpMethod, HttpRequest, HttpResponse, HttpTransport};

/// How long nobody signs in again after the console has refused it.
///
/// The console may name a longer time. Each further attempt would make a console that
/// has had too many of them wait longer, and lock the account in the end
/// (`RELOGIN_PAUSE` of aiounifi, MIT).
pub const AFTER_A_REFUSAL: Duration = Duration::from_secs(300);

/// The same when the console could not look at the password at all
/// (`RELOGIN_INTERVAL` of aiounifi).
const AFTER_NO_ANSWER: Duration = Duration::from_secs(60);

/// What UniFi OS answers when the account asks for a second factor, and what a
/// stand-alone controller says then.
const SECOND_FACTOR: u16 = 499;
const SECOND_FACTOR_REASON: &str = "api.err.Ubic2faTokenRequired";

/// The authenticated console client every API surface is built on.
pub struct ConsoleClient<T: HttpTransport> {
    console: Console,
    transport: T,
    credentials: Credentials,
    session: Mutex<Session>,
    /// How many times somebody has signed in: whoever is refused finds out by
    /// this whether another one has signed in meanwhile.
    sign_ins: AtomicU64,
    /// Held while somebody signs in.
    signing_in: tokio::sync::Mutex<SigningIn>,
    metrics: Arc<Metrics>,
}

/// How it went when somebody signed in.
#[derive(Default)]
struct SigningIn {
    refusal: Option<Refusal>,
    /// When the session there is has begun, and how long there is no other one.
    session: Option<(tokio::time::Instant, Duration)>,
}

/// The console has refused to sign in.
#[derive(Clone, Copy)]
struct Refusal {
    /// Nobody may try again before.
    until: tokio::time::Instant,
    /// How long that is.
    pause: Duration,
    why: Why,
}

/// Why a console lets nobody sign in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    /// It does not take the name and the password.
    NotAccepted,
    /// There were too many attempts.
    TooMany,
    SecondFactor,
    /// It could not look at the password.
    NotReady,
}

impl Why {
    /// `None` if nothing is to be waited for.
    const fn of(error: &UnifiError) -> Option<Self> {
        match error {
            UnifiError::Login(_) => Some(Self::NotAccepted),
            UnifiError::RateLimited { .. } => Some(Self::TooMany),
            UnifiError::SecondFactor => Some(Self::SecondFactor),
            UnifiError::Http { status: 401, .. } => Some(Self::NotReady),
            _ => None,
        }
    }
}

impl Refusal {
    /// The error for whoever wants to sign in `now`, `None` if it is over.
    fn error(self, now: tokio::time::Instant) -> Option<UnifiError> {
        let left = self.until.checked_duration_since(now)?;
        if left.is_zero() {
            return None;
        }
        let before = || "it was refused a moment ago".to_owned();
        Some(match self.why {
            Why::NotAccepted => UnifiError::Login(before()),
            Why::TooMany => UnifiError::RateLimited {
                retry_after_secs: Some(left.as_secs() + u64::from(left.subsec_nanos() > 0)),
            },
            Why::SecondFactor => UnifiError::SecondFactor,
            Why::NotReady => UnifiError::Http {
                status: 401,
                message: before(),
            },
        })
    }
}

impl<T: HttpTransport> ConsoleClient<T> {
    /// Build a client. An API-key credential primes the session immediately
    /// (there is no login round-trip); a password credential leaves the session
    /// empty until [`ConsoleClient::login`] runs.
    #[must_use]
    pub fn new(console: Console, transport: T, credentials: Credentials) -> Self {
        let session = match &credentials {
            Credentials::ApiKey(key) => Session::from_api_key(key),
            Credentials::Password { .. } => Session::new(),
        };
        Self {
            console,
            transport,
            credentials,
            session: Mutex::new(session),
            sign_ins: AtomicU64::new(0),
            signing_in: tokio::sync::Mutex::default(),
            metrics: Arc::new(Metrics::new()),
        }
    }

    /// Build a client sharing an existing metrics registry (so several pillars
    /// report into one exposition).
    #[must_use]
    pub fn with_metrics(mut self, metrics: Arc<Metrics>) -> Self {
        if self.credentials.is_api_key() {
            metrics.set_authenticated(true);
        }
        self.metrics = metrics;
        self
    }

    /// The console this client talks to.
    #[must_use]
    pub fn console(&self) -> &Console {
        &self.console
    }

    /// The underlying transport (chiefly for tests / introspection — e.g.
    /// asserting which request a [`MockTransport`](crate::transport::MockTransport)
    /// actually received).
    #[must_use]
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The shared metrics registry.
    #[must_use]
    pub fn metrics(&self) -> &Arc<Metrics> {
        &self.metrics
    }

    /// Whether the session can currently authenticate a request.
    #[must_use]
    pub fn is_authenticated(&self) -> bool {
        self.session.lock().is_authenticated()
    }

    /// Perform the login (or prime the API-key session). Idempotent: calling it
    /// again re-logs-in and refreshes the cookie + CSRF.
    ///
    /// # Errors
    /// [`UnifiError::Login`] on bad credentials / missing session token, or a
    /// transport error.
    pub async fn login(&self) -> Result<()> {
        let Some(req) = self.credentials.login_request(&self.console)? else {
            // API key: nothing to POST; the session is already primed.
            self.metrics.record_login();
            return Ok(());
        };

        let resp = self.transport.execute(req).await?;
        if !resp.is_success() {
            self.metrics.record_login_failure();
            self.metrics.record_error(resp.status);
            if resp.status == 429 {
                return Err(UnifiError::RateLimited {
                    retry_after_secs: retry_after(&resp),
                });
            }
            let reason = extract_message(&resp);
            if resp.status == SECOND_FACTOR || reason.as_deref() == Some(SECOND_FACTOR_REASON) {
                return Err(UnifiError::SecondFactor);
            }
            let is_unifi_os = self.console.kind() == ConsoleKind::UnifiOs;
            if resp.status >= 500 || (is_unifi_os && resp.status == 401) {
                // It is starting, or the program that knows the accounts is not
                // there: nobody has looked at the password yet.
                return Err(UnifiError::Http {
                    status: resp.status,
                    message: reason.unwrap_or_else(|| format!("HTTP {}", resp.status)),
                });
            }
            return Err(UnifiError::Login(format!(
                "console returned {} — {}",
                resp.status,
                reason.unwrap_or_else(|| "check username/password".into())
            )));
        }

        {
            let mut session = self.session.lock();
            // Nothing of the session before belongs to this one.
            *session = Session::new();
            session.ingest_response_headers(
                resp.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            );
            if !session.is_authenticated() {
                self.metrics.record_login_failure();
                return Err(UnifiError::Login(
                    "login succeeded but no session cookie was returned".into(),
                ));
            }
        }
        self.metrics.record_login();
        self.sign_ins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Sign in unless there is a session already.
    ///
    /// # Errors
    /// Those of [`login`](Self::login). When the console has refused to sign in
    /// before, this one is refused for [`AFTER_A_REFUSAL`] without asking it, and
    /// for the same reason.
    pub async fn ensure_session(&self) -> Result<()> {
        let before = self.sign_ins.load(Ordering::SeqCst);
        if self.is_authenticated() {
            return Ok(());
        }
        self.renew(before).await
    }

    /// Sign in again, once for everybody whose request was refused with the
    /// session number `before`.
    ///
    /// # Errors
    /// Those of [`ensure_session`](Self::ensure_session). There is no other
    /// session for an API key: [`UnifiError::Unauthorized`].
    pub async fn renew(&self, before: u64) -> Result<()> {
        if self.credentials.is_api_key() {
            return Err(UnifiError::Unauthorized("the key was refused".into()));
        }
        let mut state = self.signing_in.lock().await;
        if self.sign_ins.load(Ordering::SeqCst) != before {
            return Ok(());
        }
        let now = tokio::time::Instant::now();
        if let Some(error) = state.refusal.and_then(|before| before.error(now)) {
            return Err(error);
        }
        // A part of a console that is starting does not know a new session either.
        // The console counts them, and lets nobody sign in after too many.
        let mut next = Duration::ZERO;
        if let Some((begun, pause)) = state.session {
            if now < begun + pause {
                let why = "it has refused a session that had just begun";
                return Err(UnifiError::Unauthorized(why.to_owned()));
            }
            if now < begun + AFTER_A_REFUSAL.max(2 * pause) {
                next = (2 * pause).clamp(AFTER_NO_ANSWER, AFTER_A_REFUSAL);
            }
        }
        let last = state.refusal.take();
        self.metrics.record_reauth();
        let answer = self.login().await;
        if answer.is_ok() {
            state.session = Some((now, next));
        }
        let why = answer.as_ref().err().and_then(Why::of);
        state.refusal = why.map(|why| {
            let pause = match (why, &answer) {
                (Why::TooMany, Err(UnifiError::RateLimited { retry_after_secs })) => {
                    // It counts every attempt, so each one waits longer.
                    let last = last.filter(|last| last.why == Why::TooMany);
                    let longer = last.map_or(AFTER_A_REFUSAL, |last| 2 * last.pause);
                    let named = Duration::from_secs(retry_after_secs.unwrap_or(0));
                    named.max(longer).min(12 * AFTER_A_REFUSAL)
                }
                (Why::NotReady, _) => AFTER_NO_ANSWER,
                _ => AFTER_A_REFUSAL,
            };
            Refusal {
                until: now + pause,
                pause,
                why,
            }
        });
        answer
    }

    /// The number of the session there is now, for [`renew`](Self::renew).
    #[must_use]
    pub fn session_number(&self) -> u64 {
        self.sign_ins.load(Ordering::SeqCst)
    }

    /// The headers that say who asks, for the handshake of a WebSocket.
    #[must_use]
    pub fn session_headers(&self) -> Vec<(String, String)> {
        self.session.lock().headers()
    }

    /// Authorize and execute a request, recording metrics and recovering from a
    /// single `401` by re-logging-in and retrying.
    ///
    /// `endpoint` is the metrics label (e.g. `network/clients`). On success the
    /// raw [`HttpResponse`] is returned; a non-2xx status becomes a classified
    /// [`UnifiError`].
    ///
    /// # Errors
    /// Transport errors, or a classified HTTP error for a non-2xx response.
    pub async fn send(&self, request: HttpRequest, endpoint: &str) -> Result<HttpResponse> {
        let before = self.session_number();
        let resp = self.execute_authorized(request.clone(), endpoint).await?;

        // A silently-expired session cookie shows up as 401. Re-login once and
        // retry — but never for an API key (a 401 there is a real key problem).
        if resp.status == 401 && !self.credentials.is_api_key() {
            self.renew(before).await?;
            let retry = self.execute_authorized(request, endpoint).await?;
            return Self::classify(retry, &self.metrics);
        }
        Self::classify(resp, &self.metrics)
    }

    async fn execute_authorized(
        &self,
        request: HttpRequest,
        endpoint: &str,
    ) -> Result<HttpResponse> {
        let before = self.session_number();
        let authorized = self.session.lock().authorize(request);
        let started = Instant::now();
        let resp = self.transport.execute(authorized).await;
        let elapsed = started.elapsed().as_secs_f64();
        self.metrics.record_request(endpoint, elapsed);
        let resp = resp?;
        // A console gives out a new cookie and a new CSRF token whenever it
        // likes, and from then on takes only those (uiprotect, MIT). An answer
        // that belongs to an earlier session says nothing about this one.
        if resp.status != 401 && !self.credentials.is_api_key() && before == self.session_number() {
            self.session.lock().ingest_response_headers(
                resp.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            );
        }
        Ok(resp)
    }

    fn classify(resp: HttpResponse, metrics: &Metrics) -> Result<HttpResponse> {
        if resp.is_success() {
            return Ok(resp);
        }
        metrics.record_error(resp.status);
        Err(Self::error_of(&resp))
    }

    /// The error that `resp` is.
    fn error_of(resp: &HttpResponse) -> UnifiError {
        if resp.status == 429 {
            return UnifiError::RateLimited {
                retry_after_secs: retry_after(resp),
            };
        }
        let message = extract_message(resp).unwrap_or_else(|| format!("HTTP {}", resp.status));
        UnifiError::from_status(resp.status, message)
    }

    /// GET `url` and decode the JSON body into `R`.
    ///
    /// # Errors
    /// Transport / HTTP / decode errors.
    pub async fn get_json<R: serde::de::DeserializeOwned>(
        &self,
        url: String,
        endpoint: &str,
    ) -> Result<R> {
        let resp = self
            .send(HttpRequest::new(HttpMethod::Get, url), endpoint)
            .await?;
        resp.json_body()
    }

    /// POST `body` as JSON to `url` and decode the JSON response into `R`.
    ///
    /// # Errors
    /// Transport / HTTP / serialize / decode errors.
    pub async fn post_json<B: serde::Serialize + Sync, R: serde::de::DeserializeOwned>(
        &self,
        url: String,
        body: &B,
        endpoint: &str,
    ) -> Result<R> {
        let req = HttpRequest::new(HttpMethod::Post, url).json(body)?;
        let resp = self.send(req, endpoint).await?;
        resp.json_body()
    }

    /// Log out, clearing the local session (best-effort POST; the local session
    /// is cleared regardless of the result).
    pub async fn logout(&self) {
        if !self.credentials.is_api_key() {
            let req = HttpRequest::new(HttpMethod::Post, self.console.logout_url());
            let _ = self.execute_authorized(req, "auth/logout").await;
        }
        *self.session.lock() = match &self.credentials {
            Credentials::ApiKey(key) => Session::from_api_key(key),
            Credentials::Password { .. } => Session::new(),
        };
        self.metrics
            .set_authenticated(self.credentials.is_api_key());
    }
}

/// A handy default per-request timeout for the real transport.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

/// How many seconds the console wants to be left alone, if it says so.
fn retry_after(resp: &HttpResponse) -> Option<u64> {
    resp.header_value("retry-after")?.trim().parse().ok()
}

/// The reason in a UniFi error body: `meta.msg`, then `error`, then `message`.
fn extract_message(resp: &HttpResponse) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(&resp.body).ok()?;
    value
        .get("meta")
        .and_then(|m| m.get("msg"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("error").and_then(serde_json::Value::as_str))
        .or_else(|| value.get("message").and_then(serde_json::Value::as_str))
        .map(reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::MockTransport;

    fn unifi_os() -> Console {
        Console::unifi_os("10.0.0.1")
    }

    #[tokio::test]
    async fn login_captures_session_cookie_and_csrf() {
        let t = MockTransport::new();
        t.push(
            HttpResponse::json(200, br#"{"meta":{"rc":"ok"}}"#.to_vec())
                .with_header("Set-Cookie", "TOKEN=h.payload.s; Path=/; HttpOnly")
                .with_header("x-csrf-token", "csrf-1"),
        );
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        assert!(!client.is_authenticated());
        client.login().await.unwrap();
        assert!(client.is_authenticated());
        assert!(
            client
                .metrics()
                .render_prometheus()
                .contains("unifi_logins_total 1")
        );
    }

    #[tokio::test]
    async fn login_failure_is_login_error_and_counted() {
        let t = MockTransport::new();
        t.push(HttpResponse::json(
            400,
            br#"{"meta":{"rc":"error","msg":"api.err.Invalid"}}"#.to_vec(),
        ));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "bad"));
        let err = client.login().await.unwrap_err();
        assert!(matches!(err, UnifiError::Login(_)));
        assert!(err.to_string().contains("api.err.Invalid"));
        assert!(
            client
                .metrics()
                .render_prometheus()
                .contains("unifi_login_failures_total 1")
        );
    }

    #[tokio::test]
    async fn login_without_cookie_is_login_error() {
        let t = MockTransport::new();
        // 200 OK but no Set-Cookie: a reverse proxy / MFA wall.
        t.push(HttpResponse::json(200, b"{}".to_vec()));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        let err = client.login().await.unwrap_err();
        assert!(matches!(err, UnifiError::Login(_)));
    }

    #[tokio::test]
    async fn api_key_is_authenticated_without_login_post() {
        let t = MockTransport::new();
        let client = ConsoleClient::new(unifi_os(), t, Credentials::api_key("KEY"));
        assert!(client.is_authenticated());
        client.login().await.unwrap();
        // No request should have been sent for an API-key "login".
        // (MockTransport recorded nothing.)
    }

    #[tokio::test]
    async fn send_attaches_auth_and_returns_body() {
        let t = MockTransport::new();
        // login response, then the data response.
        t.push(
            HttpResponse::json(200, b"{}".to_vec())
                .with_header("Set-Cookie", "unifises=s; Path=/")
                .with_header("Set-Cookie", "csrf_token=cx; Path=/"),
        );
        t.push(HttpResponse::json(200, br#"{"ok":true}"#.to_vec()));
        let client = ConsoleClient::new(Console::legacy("h"), t, Credentials::password("a", "b"));
        client.login().await.unwrap();
        let resp = client
            .send(
                HttpRequest::new(HttpMethod::Get, "https://h:8443/api/s/default/stat/sta"),
                "network/clients",
            )
            .await
            .unwrap();
        assert!(resp.is_success());
    }

    #[tokio::test]
    async fn send_reauths_once_on_401_then_succeeds() {
        let t = MockTransport::new();
        // initial login
        t.push(
            HttpResponse::json(200, b"{}".to_vec())
                .with_header("Set-Cookie", "TOKEN=h.p.s; Path=/")
                .with_header("x-csrf-token", "c1"),
        );
        // first data call -> 401 (cookie expired)
        t.push(HttpResponse::json(
            401,
            br#"{"meta":{"msg":"LoginRequired"}}"#.to_vec(),
        ));
        // re-login
        t.push(
            HttpResponse::json(200, b"{}".to_vec())
                .with_header("Set-Cookie", "TOKEN=h.p2.s; Path=/")
                .with_header("x-csrf-token", "c2"),
        );
        // retry data call -> 200
        t.push(HttpResponse::json(200, br#"{"data":[]}"#.to_vec()));

        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        client.login().await.unwrap();
        let resp = client
            .send(
                HttpRequest::new(HttpMethod::Get, "https://10.0.0.1:443/x"),
                "network/devices",
            )
            .await
            .unwrap();
        assert!(resp.is_success());
        let out = client.metrics().render_prometheus();
        assert!(out.contains("unifi_reauth_total 1"));
        assert!(out.contains("unifi_logins_total 2"));
    }

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn get() -> HttpRequest {
        HttpRequest::new(HttpMethod::Get, "https://192.0.2.1:443/x")
    }

    fn signed_in(cookie: &str) -> HttpResponse {
        HttpResponse::json(200, b"{}".to_vec())
            .with_header("Set-Cookie", format!("TOKEN={cookie}; Path=/"))
            .with_header("x-csrf-token", format!("for-{cookie}"))
    }

    #[tokio::test]
    async fn the_newest_cookie_and_token_are_the_ones_that_are_sent() -> TestResult {
        let t = MockTransport::new();
        t.push(signed_in("first"));
        t.push(signed_in("second"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        client.login().await?;
        client.send(get(), "x").await?;
        client.send(get(), "x").await?;
        let sent = client.transport().last_request().ok_or("no request")?;
        assert_eq!(sent.header_value("cookie"), Some("TOKEN=second"));
        assert_eq!(sent.header_value("x-csrf-token"), Some("for-second"));
        Ok(())
    }

    #[tokio::test]
    async fn nothing_of_the_session_before_is_left_after_signing_in_again() -> TestResult {
        let t = MockTransport::new();
        t.push(signed_in("first").with_header("Set-Cookie", "other=old; Path=/"));
        t.push(HttpResponse::json(401, b"{}".to_vec()));
        t.push(signed_in("second"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        client.login().await?;
        client.send(get(), "x").await?;
        let sent = client.transport().last_request().ok_or("no request")?;
        assert_eq!(sent.header_value("cookie"), Some("TOKEN=second"));
        Ok(())
    }

    /// Two parts of the program are refused at the same moment.
    #[tokio::test]
    async fn one_sign_in_is_enough_for_everybody() -> TestResult {
        let t = MockTransport::new();
        t.push(signed_in("first"));
        t.push(signed_in("second"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        client.login().await?;
        let number = client.session_number();
        let (one, other) = tokio::join!(client.renew(number), client.renew(number));
        one?;
        other?;
        assert_eq!(client.transport().request_count(), 2);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_password_that_was_refused_is_not_tried_again_at_once() -> TestResult {
        let t = MockTransport::new();
        t.set_fallback(HttpResponse::json(403, b"{}".to_vec()));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "bad"));
        for _ in 0..3 {
            let refused = client.ensure_session().await;
            assert!(matches!(refused, Err(UnifiError::Login(_))), "{refused:?}");
        }
        assert_eq!(client.transport().request_count(), 1);
        tokio::time::advance(AFTER_A_REFUSAL).await;
        assert!(client.ensure_session().await.is_err());
        assert_eq!(client.transport().request_count(), 2);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_console_that_wants_to_be_left_alone_is() -> TestResult {
        let t = MockTransport::new();
        t.push(HttpResponse::json(429, b"{}".to_vec()).with_header("Retry-After", "900"));
        t.push(signed_in("first"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        let refused = client.ensure_session().await;
        assert!(matches!(
            refused,
            Err(UnifiError::RateLimited {
                retry_after_secs: Some(900)
            })
        ));
        tokio::time::advance(Duration::from_secs(899)).await;
        assert!(client.ensure_session().await.is_err());
        tokio::time::advance(Duration::from_secs(1)).await;
        client.ensure_session().await?;
        Ok(())
    }

    /// Nobody is to look for another password because of that.
    #[tokio::test(start_paused = true)]
    async fn to_be_left_alone_is_no_wrong_password() -> TestResult {
        let t = MockTransport::new();
        t.push(HttpResponse::json(429, b"{}".to_vec()).with_header("Retry-After", "900"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        for (after, left) in [(0, 900), (200, 700), (699, 1)] {
            tokio::time::advance(Duration::from_secs(after)).await;
            let refused = client.ensure_session().await;
            let Err(UnifiError::RateLimited { retry_after_secs }) = refused else {
                return Err(format!("after {after} seconds: {refused:?}").into());
            };
            assert_eq!(retry_after_secs, Some(left));
        }
        assert_eq!(client.transport().request_count(), 1);
        Ok(())
    }

    /// While it starts it has not looked at the password.
    #[tokio::test]
    async fn a_console_that_is_starting_has_refused_nobody() -> TestResult {
        let t = MockTransport::new();
        t.push(HttpResponse::json(503, b"starting".to_vec()));
        t.push(signed_in("first"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        let error = client.ensure_session().await.err().ok_or("no error")?;
        assert!(error.is_transient(), "{error}");
        client.ensure_session().await?;
        Ok(())
    }

    /// The console asks another program whether the password is right, and that
    /// one is not there. A wrong password is refused with a 403.
    #[tokio::test(start_paused = true)]
    async fn a_console_that_cannot_look_at_the_password_has_refused_nobody() -> TestResult {
        let t = MockTransport::new();
        t.push(HttpResponse::json(401, b"{}".to_vec()));
        t.push(signed_in("first"));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        for _ in 0..3 {
            let error = client.ensure_session().await.err().ok_or("no error")?;
            assert!(
                matches!(error, UnifiError::Http { status: 401, .. }),
                "{error}"
            );
        }
        assert_eq!(client.transport().request_count(), 1, "it is given time");
        tokio::time::advance(Duration::from_secs(60)).await;
        client.ensure_session().await?;
        Ok(())
    }

    /// A stand-alone controller says it in another way than UniFi OS.
    #[tokio::test(start_paused = true)]
    async fn an_account_with_a_second_factor_is_told_from_a_wrong_password() -> TestResult {
        let reason = br#"{"meta":{"rc":"error","msg":"api.err.Ubic2faTokenRequired"}}"#;
        for (console, status, body) in [
            (unifi_os(), 499, &b"{}"[..]),
            (Console::legacy("192.0.2.1"), 400, &reason[..]),
        ] {
            let t = MockTransport::new();
            t.set_fallback(HttpResponse::json(status, body.to_vec()));
            let client = ConsoleClient::new(console, t, Credentials::password("a", "b"));
            for _ in 0..2 {
                let error = client.ensure_session().await.err().ok_or("no error")?;
                assert!(
                    matches!(error, UnifiError::SecondFactor),
                    "{status}: {error}"
                );
            }
            assert_eq!(client.transport().request_count(), 1);
        }
        Ok(())
    }

    /// It lets everybody sign in, and one of its parts knows nobody yet.
    #[derive(Default)]
    struct Starting(AtomicU64);

    #[async_trait::async_trait]
    impl HttpTransport for Starting {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse> {
            if !request.url.ends_with("/api/auth/login") {
                return Ok(HttpResponse::json(401, b"{}".to_vec()));
            }
            let number = self.0.fetch_add(1, Ordering::SeqCst);
            Ok(signed_in(&number.to_string()))
        }
    }

    /// Another session would not help, and the console counts them.
    #[tokio::test(start_paused = true)]
    async fn nobody_signs_in_again_and_again_while_a_part_is_starting() -> TestResult {
        let sign_in = Credentials::password("a", "b");
        let client = ConsoleClient::new(unifi_os(), Starting::default(), sign_in);
        client.ensure_session().await?;
        let mut sign_ins = Vec::new();
        for _ in 0..80 {
            let refused = client.send(get(), "x").await;
            assert!(matches!(refused, Err(UnifiError::Unauthorized(_))));
            sign_ins.push(client.transport().0.load(Ordering::SeqCst));
            tokio::time::advance(Duration::from_secs(15)).await;
        }
        // At once, and then after one minute, two, four, and five each time.
        for (minutes, expected) in [(0, 2), (1, 3), (3, 4), (7, 5), (12, 6), (17, 7)] {
            assert_eq!(sign_ins[4 * minutes], expected, "{minutes} minutes");
        }
        Ok(())
    }

    /// Each attempt while it wants to be left alone makes it longer.
    #[tokio::test(start_paused = true)]
    async fn the_pause_is_longer_each_time_that_there_were_too_many() -> TestResult {
        let t = MockTransport::new();
        t.set_fallback(HttpResponse::json(429, b"{}".to_vec()));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::password("a", "b"));
        let mut asked = 0;
        for pause in [300, 600, 1200, 2400, 3600, 3600] {
            assert!(client.ensure_session().await.is_err());
            asked += 1;
            tokio::time::advance(Duration::from_secs(pause - 1)).await;
            assert!(client.ensure_session().await.is_err());
            assert_eq!(client.transport().request_count(), asked, "{pause}");
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn api_key_401_does_not_reauth() {
        let t = MockTransport::new();
        t.push(HttpResponse::json(401, br#"{"error":"bad key"}"#.to_vec()));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::api_key("KEY"));
        let err = client
            .send(
                HttpRequest::new(HttpMethod::Get, "https://10.0.0.1:443/x"),
                "network/clients",
            )
            .await
            .unwrap_err();
        assert!(matches!(err, UnifiError::Unauthorized(_)));
        // exactly one request: no re-login attempt
        assert_eq!(client.transport().request_count(), 1);
    }

    /// Only the reason that the console gives, and on one line of a log.
    #[tokio::test]
    async fn an_error_has_the_reason_and_nothing_else_of_the_answer() -> TestResult {
        let t = MockTransport::new();
        let long = "x".repeat(1000);
        let answer = format!(
            r#"{{"meta":{{"rc":"error","msg":"api.err.\nBusy {long}"}},"data":[{{"name":"Kestrel"}}]}}"#
        );
        t.push(HttpResponse::json(500, answer));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::api_key("K"));
        let error = client.send(get(), "x").await.err().ok_or("no error")?;
        let printed = format!("{error} {error:?}");
        assert!(printed.contains("api.err. Busy"), "{printed}");
        assert!(!printed.contains("Kestrel"), "{printed}");
        assert!(printed.len() < 400, "{}", printed.len());
        Ok(())
    }

    #[tokio::test]
    async fn non_success_status_is_classified_with_message() {
        let t = MockTransport::new();
        t.push(HttpResponse::json(
            500,
            br#"{"meta":{"rc":"error","msg":"server boom"}}"#.to_vec(),
        ));
        let client = ConsoleClient::new(unifi_os(), t, Credentials::api_key("K"));
        let err = client
            .send(
                HttpRequest::new(HttpMethod::Get, "https://10.0.0.1:443/x"),
                "network/devices",
            )
            .await
            .unwrap_err();
        match err {
            UnifiError::Http {
                status, message, ..
            } => {
                assert_eq!(status, 500);
                assert_eq!(message, "server boom");
            }
            other => panic!("expected Http, got {other:?}"),
        }
    }
}

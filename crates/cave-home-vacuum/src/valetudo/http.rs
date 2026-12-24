// SPDX-License-Identifier: Apache-2.0
//! Requests to a robot at its address, and the events it sends from there.
//!
//! Every answer has a time and a size, and none goes through a proxy or follows
//! a redirect. A password is sent when the robot has asked for one and to
//! nothing that does not say that it is Valetudo; it goes over the home network
//! as it is, because Valetudo speaks plain HTTP.

use super::order::{Order, quiet_as_json};
use super::wire::DndConfiguration;
use reqwest::{Client, Method, Response, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::{Instant, timeout, timeout_at};

/// The longest answer that is read, unless it is a map.
pub const LONGEST_ANSWER: usize = 256 * 1024;

/// In every answer of Valetudo, also in one that asks for a password
/// (`backend/lib/webserver/middlewares/VersionMiddleware.js`).
const SIGN: &str = "x-valetudo-version";

/// How long something may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub connect: Duration,
    pub answer: Duration,
    /// A map can be large, and the robot busy.
    pub map: Duration,
    /// Valetudo says something every five seconds in a stream that is open,
    /// if only that it is there.
    pub quiet: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            answer: Duration::from_secs(10),
            map: Duration::from_secs(30),
            quiet: Duration::from_secs(20),
        }
    }
}

/// Name and password for the page of a robot, if somebody has set them there.
/// The password shows up nowhere.
#[derive(Clone, PartialEq, Eq)]
pub struct SignIn {
    pub name: String,
    pub password: String,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignIn(..)")
    }
}

/// Where a robot is reached: a host with or without a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address(Url);

/// This is no address of a robot.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is no address of a robot vacuum — it looks like `192.0.2.30`")]
pub struct NoAddress(String);

impl Address {
    /// `192.0.2.30`, `robot.example.org:8080` or `http://192.0.2.30/`.
    ///
    /// # Errors
    /// It is something else.
    pub fn parse(text: &str) -> Result<Self, NoAddress> {
        // Somebody may have put a password in front of it.
        let shown = text.rsplit('@').next().unwrap_or_default();
        let wrong = || NoAddress(shown.chars().take(80).collect());
        let host = text.trim();
        let host = host.strip_prefix("http://").unwrap_or(host);
        let url = Url::parse(&format!("http://{host}")).map_err(|_| wrong())?;
        let is_bare = url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && !host.contains("//");
        if is_bare && url.has_host() {
            Ok(Self(url))
        } else {
            Err(wrong())
        }
    }

    pub(super) fn of(address: IpAddr, port: u16) -> Option<Self> {
        let host = std::net::SocketAddr::new(address, port);
        Self::parse(&host.to_string()).ok()
    }

    /// Its address in the network, unless it is written as a name.
    pub(super) fn ip(&self) -> Option<IpAddr> {
        let host = self.0.host_str()?;
        host.trim_matches(['[', ']']).parse().ok()
    }

    fn url(&self, path: &str) -> Option<Url> {
        self.0.join(path).ok()
    }
}

/// As a person writes it.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.host_str().unwrap_or_default())?;
        self.0.port().map_or(Ok(()), |port| write!(f, ":{port}"))
    }
}

/// Why a request came to nothing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Fault {
    /// Nobody answers, or not in time.
    #[error("no answer: {0}")]
    NoAnswer(String),
    /// It wants a password, and the home has none for it.
    #[error("a password is needed")]
    NeedsPassword,
    #[error("the password is wrong")]
    WrongPassword,
    /// It has answered, and is no robot with Valetudo.
    #[error("something else is at this address: {0}")]
    SomethingElse(String),
    /// It says that it will not or cannot.
    #[error("refused with {0}: {1}")]
    Refused(u16, String),
    #[error("the answer is not understood: {0}")]
    Odd(String),
}

impl Fault {
    /// Whether the robot was there and has answered.
    pub const fn is_an_answer(&self) -> bool {
        matches!(self, Self::Refused(..) | Self::Odd(_))
    }
}

fn no_answer(error: &reqwest::Error) -> Fault {
    // The error itself only says what was tried, and its cause why it failed.
    let mut why = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        why = error.to_string();
        cause = error.source();
    }
    Fault::NoAnswer(why)
}

/// The way to one address.
pub struct Http {
    client: Client,
    pub address: Address,
    sign_in: Option<SignIn>,
    /// Whether the robot has asked for the password since somebody looked who
    /// it is.
    wants_password: AtomicBool,
    pub limits: Limits,
    /// Held while something is asked of the robot, so that it has one thing to
    /// do at a time and hears them in their order.
    lane: Mutex<()>,
}

impl Http {
    /// # Errors
    /// The system gives nothing to connect with.
    pub fn new(
        address: Address,
        sign_in: Option<SignIn>,
        limits: Limits,
    ) -> Result<Self, reqwest::Error> {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(limits.connect)
            // The home and the adapter ask from different runtimes, and a
            // connection belongs to the one that has opened it.
            .pool_max_idle_per_host(0)
            .build()?;
        Ok(Self {
            client,
            address,
            sign_in,
            wants_password: AtomicBool::new(false),
            limits,
            lane: Mutex::new(()),
        })
    }

    /// Begin anew without the password: something else may be at the address by
    /// now.
    pub fn begin(&self) {
        self.wants_password.store(false, Ordering::SeqCst);
    }

    /// What `path` says, below `/api/v2/`.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Fault> {
        let until = Instant::now() + self.limits.answer;
        let text = self
            .answer(Method::GET, path, None, LONGEST_ANSWER, until)
            .await?;
        serde_json::from_slice(&text).map_err(|error| Fault::Odd(error.to_string()))
    }

    /// The map as text.
    pub async fn map(&self, longest: usize) -> Result<Vec<u8>, Fault> {
        let until = Instant::now() + self.limits.map;
        self.answer(Method::GET, "robot/state/map", None, longest, until)
            .await
    }

    /// Ask the robot for `order`.
    pub async fn ask(&self, order: &Order) -> Result<(), Fault> {
        let _turn = self.lane.lock().await;
        let (path, body) = match (order.request(), order) {
            (Some(request), _) => request,
            (None, Order::Quiet(change)) => {
                let path = "robot/capabilities/DoNotDisturbCapability";
                let before: DndConfiguration = self.get(path).await?;
                let before = before
                    .into_quiet()
                    .ok_or_else(|| Fault::Odd("no time to be quiet".to_owned()))?;
                let after = quiet_as_json(change.of(before));
                ("DoNotDisturbCapability".to_owned(), after)
            }
            (None, _) => return Err(Fault::Odd("nobody knows how to say that".to_owned())),
        };
        let path = format!("robot/capabilities/{path}");
        let until = Instant::now() + self.limits.answer;
        self.answer(Method::PUT, &path, Some(&body), LONGEST_ANSWER, until)
            .await?;
        Ok(())
    }

    /// Open a stream of events.
    pub async fn listen(&self, path: &str, longest: usize) -> Result<Events, Fault> {
        let until = Instant::now() + self.limits.answer;
        let response = self.send(Method::GET, path, None, until).await?;
        let response = good(response, until).await?;
        let kind = response.headers().get(reqwest::header::CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok());
        if !kind.is_some_and(|kind| kind.starts_with("text/event-stream")) {
            return Err(Fault::SomethingElse("it sends no events".to_owned()));
        }
        Ok(Events {
            response,
            lines: Lines::new(longest),
            unread: std::collections::VecDeque::new(),
            quiet: self.limits.quiet,
            heard_at: Instant::now(),
        })
    }

    async fn answer(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        longest: usize,
        until: Instant,
    ) -> Result<Vec<u8>, Fault> {
        let response = self.send(method, path, body, until).await?;
        let response = good(response, until).await?;
        read(response, longest, until).await
    }

    /// Send a request, and once more with the password if the robot asks for
    /// it. The answer can be a refusal, but of nothing that has to do with a
    /// password.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        until: Instant,
    ) -> Result<Response, Fault> {
        let url = self.address.url(&format!("/api/v2/{path}"));
        let url = url.ok_or_else(|| Fault::Odd(format!("no path: {path}")))?;
        loop {
            let has_asked = self.wants_password.load(Ordering::SeqCst);
            let mut request = self.client.request(method.clone(), url.clone());
            if let (true, Some(sign_in)) = (has_asked, &self.sign_in) {
                request = request.basic_auth(&sign_in.name, Some(&sign_in.password));
            }
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = timeout_at(until, request.send()).await;
            let response = response.map_err(|_| too_slow())?;
            let response = response.map_err(|error| no_answer(&error))?;
            if !response.headers().contains_key(SIGN) {
                let status = response.status();
                return Err(Fault::SomethingElse(format!("it answers with {status}")));
            }
            if response.status() != StatusCode::UNAUTHORIZED {
                return Ok(response);
            }
            if self.sign_in.is_none() {
                return Err(Fault::NeedsPassword);
            }
            if has_asked {
                return Err(Fault::WrongPassword);
            }
            self.wants_password.store(true, Ordering::SeqCst);
        }
    }
}

fn too_slow() -> Fault {
    Fault::NoAnswer("it takes too long".to_owned())
}

/// `response` if the robot has done what it was asked.
async fn good(response: Response, until: Instant) -> Result<Response, Fault> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    // It says why, as a JSON string.
    let why = read(response, 4096, until).await.unwrap_or_default();
    let why =
        serde_json::from_slice(&why).unwrap_or_else(|_| String::from_utf8_lossy(&why).into_owned());
    let why = super::facts::one_line(&why).unwrap_or_default();
    Err(Fault::Refused(status.as_u16(), why))
}

/// The whole body of `response`, if it is not longer than `longest` and there
/// until `until`.
async fn read(mut response: Response, longest: usize, until: Instant) -> Result<Vec<u8>, Fault> {
    let mut text = Vec::new();
    loop {
        let piece = timeout_at(until, response.chunk()).await;
        let piece = piece.map_err(|_| too_slow())?;
        let Some(piece) = piece.map_err(|error| no_answer(&error))? else {
            return Ok(text);
        };
        if text.len() + piece.len() > longest {
            return Err(Fault::Odd("it is too long".to_owned()));
        }
        text.extend_from_slice(&piece);
    }
}

/// The lines of a stream, put together from pieces that end anywhere. One that
/// is too long is skipped up to its end, and the stream goes on.
struct Lines {
    line: Vec<u8>,
    longest: usize,
    is_skipping: bool,
}

/// What a piece of the stream has completed.
#[derive(Debug, PartialEq, Eq)]
enum Line {
    Text(Vec<u8>),
    TooLong,
}

impl Lines {
    const fn new(longest: usize) -> Self {
        Self {
            line: Vec::new(),
            longest,
            is_skipping: false,
        }
    }

    fn push(&mut self, piece: &[u8]) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut pieces = piece.split(|byte| *byte == b'\n').peekable();
        while let Some(piece) = pieces.next() {
            if !self.is_skipping && self.line.len() + piece.len() > self.longest {
                self.is_skipping = true;
                self.line = Vec::new();
            }
            if !self.is_skipping {
                self.line.extend_from_slice(piece);
            }
            if pieces.peek().is_none() {
                break;
            }
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            lines.push(if std::mem::take(&mut self.is_skipping) {
                Line::TooLong
            } else {
                Line::Text(line)
            });
        }
        lines
    }
}

/// A stream of events that is open. Valetudo puts each event into one line of
/// data (`backend/lib/webserver/middlewares/sse`).
pub struct Events {
    response: Response,
    lines: Lines,
    /// What has come and has not been handed out.
    unread: std::collections::VecDeque<Vec<u8>>,
    quiet: Duration,
    /// When the last line was complete.
    heard_at: Instant,
}

impl Events {
    /// The data of the next event. One that is too long is left out.
    ///
    /// Nothing is lost when this is dropped before it is done.
    ///
    /// # Errors
    /// The stream has ended, or nothing has come for too long.
    pub async fn next(&mut self) -> Result<Vec<u8>, Fault> {
        loop {
            if let Some(data) = self.unread.pop_front() {
                return Ok(data);
            }
            let piece = timeout_at(self.heard_at + self.quiet, self.response.chunk()).await;
            let piece =
                piece.map_err(|_| Fault::NoAnswer("it says nothing any more".to_owned()))?;
            let Some(piece) = piece.map_err(|error| no_answer(&error))? else {
                return Err(Fault::NoAnswer("it has ended the connection".to_owned()));
            };
            for line in self.lines.push(&piece) {
                self.heard_at = Instant::now();
                match line {
                    Line::Text(line) => {
                        if let Some(data) = line.strip_prefix(b"data:") {
                            self.unread.push_back(data.to_vec());
                        }
                    }
                    Line::TooLong => {
                        tracing::debug!(target: "cave_home_vacuum", "an event is too long");
                    }
                }
            }
        }
    }
}

/// Wait for `step` as long as `limit` says.
pub async fn within<T>(
    limit: Duration,
    step: impl Future<Output = Result<T, Fault>>,
) -> Result<T, Fault> {
    timeout(limit, step)
        .await
        .unwrap_or_else(|_| Err(too_slow()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (text, shown) in [
            ("192.0.2.30", "192.0.2.30"),
            (" http://192.0.2.30:8080/ ", "192.0.2.30:8080"),
            ("robot.example.org", "robot.example.org"),
            ("[2001:db8::7]:81", "[2001:db8::7]:81"),
        ] {
            let address = Address::parse(text).map(|address| address.to_string());
            assert_eq!(address, Ok(shown.to_owned()));
        }
        for text in [
            "",
            "https://192.0.2.30",
            "192.0.2.30/page",
            "a:b@192.0.2.30",
            "192.0.2.30?x",
            "192.0.2.30:99999",
            "two words",
        ] {
            assert!(Address::parse(text).is_err(), "{text}");
        }
        let error = Address::parse("robbie:opensesame@192.0.2.30/x");
        let error = error.map_err(|error| error.to_string());
        assert!(error.is_err_and(|error| !error.contains("sesame")));
    }

    #[test]
    fn a_password_is_never_printed() {
        let sign_in = SignIn {
            name: "robbie".to_owned(),
            password: "opensesame".to_owned(),
        };
        assert_eq!(format!("{sign_in:?}"), "SignIn(..)");
    }

    #[test]
    fn lines_are_put_together_and_long_ones_skipped() {
        let mut lines = Lines::new(8);
        let text = |text: &str| Line::Text(text.as_bytes().to_vec());
        assert_eq!(lines.push(b"da"), []);
        assert_eq!(
            lines.push(b"ta: a\r\n\n: x\nab"),
            [text("data: a"), text(""), text(": x")]
        );
        assert_eq!(lines.push(b"cdefg"), []);
        assert_eq!(lines.push(b"hi"), []);
        assert_eq!(lines.push(&[b'x'; 100]), []);
        assert_eq!(
            lines.push(b"yz\n12345678\n"),
            [Line::TooLong, text("12345678")]
        );
    }
}

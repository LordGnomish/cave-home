// SPDX-License-Identifier: Apache-2.0
//! For the tests of the adapters: a home in a folder of its own whose clock
//! the test holds, and a device that answers over HTTP on 127.0.0.1.

use cave_home_hub::{Event, HassError, Home, HomeConfig, NewEntity, TestClock};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(30);

/// Take `step`, or fail the test when it is not done in time.
///
/// # Errors
/// It is not.
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// Pauses for a test, and as much time for an answer as in a home: a busy
/// computer is no reason for a device to be gone.
#[must_use]
pub fn quick() -> crate::Pace {
    crate::Pace {
        poll: Duration::from_millis(20),
        first_pause: Duration::from_millis(10),
        longest_pause: Duration::from_millis(80),
        ..crate::Pace::default()
    }
}

/// The same for a device that says nothing at all: nobody waits long for it.
#[must_use]
pub fn impatient() -> crate::Pace {
    crate::Pace {
        answer: Duration::from_millis(400),
        ..quick()
    }
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    /// # Errors
    /// It cannot be made.
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-energy-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A running home.
#[derive(Debug)]
pub struct TestHome {
    pub home: Home,
    pub clock: TestClock,
    zone: String,
    pub scratch: Scratch,
}

impl TestHome {
    /// A home with nothing in it, where it is `start`, in the time zone
    /// `zone`.
    ///
    /// # Errors
    /// It does not start.
    pub fn at(start: OffsetDateTime, zone: &str) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let clock = TestClock::at(start);
        Ok(Self {
            home: home(&scratch, &clock, zone)?,
            clock,
            zone: zone.to_owned(),
            scratch,
        })
    }

    /// Stop the home, and start it again with what it knows. The clock goes
    /// on.
    ///
    /// # Errors
    /// It does not stop or start.
    pub async fn restart(self) -> Result<Self, TestError> {
        within("the stop of the home", self.home.stop()).await??;
        Ok(Self {
            home: home(&self.scratch, &self.clock, &self.zone)?,
            ..self
        })
    }

    /// # Errors
    /// The home does not stop.
    pub async fn stop(self) -> TestResult {
        within("the stop of the home", self.home.stop()).await??;
        Ok(())
    }

    /// The state of `entity_id`, if the home knows it.
    #[must_use]
    pub fn state(&self, entity_id: &str) -> Option<String> {
        Some(self.home.states().get(entity_id)?.state)
    }

    /// One attribute of `entity_id`, `null` if there is none.
    #[must_use]
    pub fn attribute(&self, entity_id: &str, name: &str) -> Value {
        let state = self.home.states().get(entity_id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    /// Every entity and its state.
    #[must_use]
    pub fn shown(&self) -> Vec<(String, String)> {
        let states = self.home.states().all(None).into_iter();
        states.map(|state| (state.entity_id, state.state)).collect()
    }

    /// Wait until `is_so`.
    ///
    /// # Errors
    /// It does not come to that.
    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn(&Self) -> bool + Send + Sync,
    ) -> TestResult {
        let news = Arc::new(Notify::new());
        let teller = news.clone();
        let _listening = self
            .home
            .bus()
            .async_listen_dyn("*", Arc::new(move |_: &Event| teller.notify_one()));
        within(what, async {
            while !is_so(self) {
                news.notified().await;
            }
        })
        .await
        .map_err(|error| format!("{error}; the home has {:?}", self.shown()).into())
    }

    /// Wait until `entity_id` is in `state`.
    ///
    /// # Errors
    /// It does not come to that.
    pub async fn until_it_is(&self, entity_id: &str, state: &str) -> TestResult {
        let what = format!("{entity_id} is {state}");
        self.until(&what, |home| {
            home.state(entity_id).as_deref() == Some(state)
        })
        .await
    }

    /// Wait until each of these is in its state.
    ///
    /// # Errors
    /// It does not come to that.
    pub async fn until_they_are(&self, states: &[(&str, &str)]) -> TestResult {
        for (entity_id, state) in states {
            self.until_it_is(entity_id, state).await?;
        }
        Ok(())
    }

    /// Add a sensor that the test itself is, and returns its id.
    ///
    /// # Errors
    /// The home does not take it.
    pub fn sensor(&self, name: &str) -> Result<String, TestError> {
        let entity = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: "sensor".to_owned(),
            name: name.to_owned(),
            device: None,
        };
        Ok(self.home.add_entity(entity, None)?)
    }

    /// Have the sensor `entity_id` say `value` in `unit`.
    ///
    /// # Errors
    /// There is no such sensor.
    pub fn says(&self, entity_id: &str, value: &str, unit: &str) -> TestResult {
        let unit = ("unit_of_measurement".to_owned(), json!(unit));
        self.home.report(entity_id, value, [unit].into())?;
        Ok(())
    }

    /// Call a service of the home, `number.set_value` say, as somebody who is not
    /// the test.
    ///
    /// # Errors
    /// What the caller is told.
    pub async fn call(&self, service: &str, data: Value) -> Result<(), HassError> {
        let (domain, service) = service.split_once('.').unwrap_or_default();
        let services = self.home.services();
        let call = services.call(domain, service, Some(data), None, false);
        let answer = within("the call of a service", call).await;
        answer.map_err(|error| HassError::Other(error.to_string()))??;
        Ok(())
    }

    /// The same, and what the caller is told when it does not work.
    ///
    /// # Errors
    /// It has worked.
    pub async fn refused(&self, service: &str, data: Value) -> Result<String, TestError> {
        let error = self.call(service, data).await.err();
        Ok(error.ok_or("it has worked")?.to_string())
    }
}

fn home(scratch: &Scratch, clock: &TestClock, zone: &str) -> Result<Home, TestError> {
    let config = HomeConfig {
        data_dir: scratch.path().join("home"),
    };
    let clock = clock.clock().in_zone(zone)?;
    Ok(Home::prepare(config)?.with_clock(clock).start())
}

/// What a device was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// `GET /api/state` say.
    pub what: String,
    /// The lines before the body, in small letters where HTTP makes no
    /// difference.
    pub head: String,
    pub body: String,
}

impl Asked {
    /// The value of the line `name` of the head.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// How a device answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// With this status and body.
    With(u16, String),
    /// With these bytes, whatever they are.
    Bytes(Vec<u8>),
    /// Not at all: it keeps the connection and says nothing.
    Silence,
}

type Answer = dyn Fn(&Asked) -> Reply + Send + Sync;
type HandOver = dyn Fn(TcpStream) -> futures::future::BoxFuture<'static, ()> + Send + Sync;

/// A device that answers over HTTP.
pub struct Device {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    running: Option<JoinHandle<()>>,
}

struct Shared {
    answer: Box<Answer>,
    /// The connections whose question begins with `GET /ws`.
    line: Option<Box<HandOver>>,
    asked: Mutex<Vec<Asked>>,
    news: Notify,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Device").field(&self.address).finish()
    }
}

impl Device {
    /// Plug it in. `answer` says what it says to a question.
    ///
    /// # Errors
    /// There is no place for it.
    pub async fn plug_in(
        answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static,
    ) -> Result<Self, TestError> {
        Self::start(Box::new(answer), None).await
    }

    /// The same for one with a WebSocket at `/ws`, which `line` has from its
    /// first byte.
    ///
    /// # Errors
    /// There is no place for it.
    pub async fn with_line(
        answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static,
        line: impl Fn(TcpStream) -> futures::future::BoxFuture<'static, ()> + Send + Sync + 'static,
    ) -> Result<Self, TestError> {
        Self::start(Box::new(answer), Some(Box::new(line))).await
    }

    async fn start(answer: Box<Answer>, line: Option<Box<HandOver>>) -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut device = Self {
            address: listener.local_addr()?,
            shared: Arc::new(Shared {
                answer,
                line,
                asked: Mutex::default(),
                news: Notify::new(),
            }),
            running: None,
        };
        device.run(listener);
        Ok(device)
    }

    fn run(&mut self, listener: TcpListener) {
        let shared = self.shared.clone();
        self.running = Some(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                connections.spawn(serve(shared.clone(), stream));
                while connections.try_join_next().is_some() {}
            }
        }));
    }

    /// Take its power: every connection is gone.
    pub async fn unplug(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
            let _ = running.await;
        }
    }

    /// Give it power again, in the same place.
    ///
    /// # Errors
    /// The place is taken.
    pub async fn plug_in_again(&mut self) -> TestResult {
        let listener = same_place(self.address).await?;
        self.run(listener);
        Ok(())
    }

    /// Everything it was asked, in this order.
    #[must_use]
    pub fn asked(&self) -> Vec<Asked> {
        self.shared.asked.lock().clone()
    }

    /// The orders it was given: every `POST`.
    #[must_use]
    pub fn orders(&self) -> Vec<Asked> {
        let mut asked = self.asked();
        asked.retain(|asked| asked.what.starts_with("POST "));
        asked
    }

    /// Wait until it was asked for `what` this often.
    ///
    /// # Errors
    /// It is not.
    pub async fn is_asked(&self, what: &str, times: usize) -> TestResult {
        within(&format!("{what} for the {times}. time"), async {
            loop {
                let next = self.shared.news.notified();
                let asked = self.asked();
                if asked.iter().filter(|asked| asked.what == what).count() >= times {
                    return;
                }
                next.await;
            }
        })
        .await
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }
}

/// Listen at `address` again. The system may need a moment to give the place
/// back.
///
/// # Errors
/// It does not.
pub async fn same_place(address: SocketAddr) -> Result<TcpListener, TestError> {
    within("the same place", async {
        loop {
            match TcpListener::bind(address).await {
                Ok(listener) => return listener,
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
    })
    .await
}

/// One connection: one question, or a line.
async fn serve(shared: Arc<Shared>, mut stream: TcpStream) -> Option<()> {
    if let Some(line) = &shared.line {
        let mut begin = [0; 7];
        while stream.peek(&mut begin).await.ok()? < begin.len() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        if &begin == b"GET /ws" {
            line(stream).await;
            return Some(());
        }
    }
    let asked = question(&mut stream).await?;
    let reply = (shared.answer)(&asked);
    shared.asked.lock().push(asked);
    shared.news.notify_waiters();
    let bytes = match reply {
        Reply::With(status, body) => format!(
            "HTTP/1.1 {status} x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes(),
        Reply::Bytes(bytes) => bytes,
        Reply::Silence => std::future::pending().await,
    };
    stream.write_all(&bytes).await.ok()?;
    stream.shutdown().await.ok()
}

async fn question(stream: &mut TcpStream) -> Option<Asked> {
    let mut bytes = Vec::new();
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break end + 4;
        }
        if stream.read_buf(&mut bytes).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(bytes.get(..end)?.to_vec()).ok()?;
    let what = head.lines().next()?.rsplit_once(' ')?.0.to_owned();
    let mut asked = Asked {
        what,
        head,
        body: String::new(),
    };
    let length = asked.header("content-length");
    let length: usize = length.and_then(|length| length.parse().ok()).unwrap_or(0);
    while bytes.len() < end + length {
        if stream.read_buf(&mut bytes).await.ok()? == 0 {
            return None;
        }
    }
    asked.body = String::from_utf8(bytes.get(end..end + length)?.to_vec()).ok()?;
    Some(asked)
}

/// What the program says to the person at the hub, on the thread of the test.
/// A test of tokio has one thread, on which its adapters run as well.
#[derive(Debug)]
pub struct Log(Lines);

type Lines = Arc<Mutex<Vec<String>>>;

thread_local! {
    /// Who listens on this thread.
    static LISTENING: RefCell<Option<Lines>> = const { RefCell::new(None) };
}

impl Log {
    /// Everything from now on.
    #[must_use]
    pub fn listen() -> Self {
        // There is one listener for the whole process. `tracing` remembers for
        // each place in the program whether somebody listens there, and would
        // not ask again after a thread on which nobody does.
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            // It fails if the test has one of its own, which hears everything.
            let _ = tracing::subscriber::set_global_default(Listener);
        });
        let lines = Lines::default();
        LISTENING.set(Some(lines.clone()));
        Self(lines)
    }

    /// The warnings and errors so far.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.0.lock().clone()
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        LISTENING.set(None);
    }
}

struct Listener;

struct Line(String);

impl tracing::field::Visit for Line {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl tracing::Subscriber for Listener {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("cave_home") && *metadata.level() <= tracing::Level::WARN
    }
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        LISTENING.with_borrow(|lines| {
            if let Some(lines) = lines {
                lines.lock().push(line.0);
            }
        });
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

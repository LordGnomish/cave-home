// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home with a clock of the test, a folder with
//! calendars, and a web server.
//!
//! The clock also goes on by itself, as fast as a real one, so nothing here
//! depends on a single second.

use cave_home_automation::rules::from_text;
use cave_home_calendar::home::{Address, CalendarConfig, Calendars, CalendarsConfig, Source};
use cave_home_hub::{
    BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity, TestClock,
};
use serde_json::Value;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    let done = timeout(WAIT, step).await;
    done.map_err(|_| format!("not within {} seconds", WAIT.as_secs()).into())
}

/// Waits until `holds` does.
pub async fn until(holds: impl Fn() -> bool + Send + Sync) -> TestResult {
    within(async {
        while !holds() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
}

pub const fn minutes(count: u64) -> Duration {
    Duration::from_secs(count * 60)
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-calendar-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The home with its data in this folder, by the clock of `hands` in `zone`.
    pub fn home(&self, hands: &TestClock, zone: &str) -> Result<Home, TestError> {
        let config = HomeConfig {
            data_dir: self.0.clone(),
        };
        let clock = hands.clock().in_zone(zone)?;
        Ok(Home::prepare(config)?.with_clock(clock).start())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The text of a calendar with `lines` in it.
pub fn text(lines: &str) -> String {
    let lines: Vec<&str> = lines.trim().lines().map(str::trim_start).collect();
    format!(
        "BEGIN:VCALENDAR\r\n{}\r\nEND:VCALENDAR\r\n",
        lines.join("\r\n")
    )
}

/// One event on `day`, all day long.
pub fn whole_day(day: &str, name: &str) -> String {
    text(&format!(
        "BEGIN:VEVENT\nUID:{name}\nSUMMARY:{name}\nDTSTART;VALUE=DATE:{day}\nEND:VEVENT"
    ))
}

/// `calendar.family`, in the file `family.ics`.
pub fn family() -> CalendarConfig {
    CalendarConfig {
        id: "family".to_owned(),
        name: "Family".to_owned(),
        source: Source::File("family.ics".into()),
    }
}

/// `calendar.bins`, at `address`.
pub fn bins(address: &str) -> Result<CalendarConfig, TestError> {
    Ok(CalendarConfig {
        id: "bins".to_owned(),
        name: "Bins".to_owned(),
        source: Source::Internet {
            address: Address::new(address)?,
            every: None,
        },
    })
}

pub fn only(calendar: CalendarConfig) -> CalendarsConfig {
    CalendarsConfig {
        calendars: vec![calendar],
    }
}

/// What the lamp was asked for, and when, by the clock of the home.
pub type Asked = UnboundedReceiver<(Command, OffsetDateTime)>;

struct Lamp {
    home: Home,
    asked: UnboundedSender<(Command, OffsetDateTime)>,
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.asked.send((command, self.home.clock().now()));
        Box::pin(async move {
            noted.map_err(|_| ControlError::Unreachable("the test is over".to_owned()))
        })
    }
}

fn add_lamp(home: &Home) -> Result<Asked, TestError> {
    let (sender, asked) = unbounded_channel();
    let lamp = NewEntity {
        platform: "test".to_owned(),
        unique_id: "1".to_owned(),
        domain: "light".to_owned(),
        name: "Lamp".to_owned(),
        device: None,
    };
    let control = Lamp {
        home: home.clone(),
        asked: sender,
    };
    home.add_entity(lamp, Some(Arc::new(control)))?;
    Ok(asked)
}

/// Has the home follow the rules in the text of an automations.yaml.
pub fn add_rules(home: &Home, text: &str) -> TestResult {
    let file = from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    Ok(())
}

/// A home at work.
pub struct Rig {
    pub home: Home,
    pub hands: TestClock,
    pub calendars: Calendars,
    pub asked: Asked,
    // Behind the home, which has files in it.
    pub scratch: Scratch,
}

impl Rig {
    /// A home in `zone`, where it is `start`, with `family.ics` in its folder,
    /// the lamp `light.lamp` and the rules in `rules`.
    pub async fn with_file(
        start: OffsetDateTime,
        zone: &str,
        calendar: &str,
        rules: &str,
    ) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        std::fs::write(scratch.path().join("family.ics"), calendar)?;
        Self::new(scratch, (start, zone), only(family()), rules).await
    }

    pub async fn new(
        scratch: Scratch,
        (start, zone): (OffsetDateTime, &str),
        config: CalendarsConfig,
        rules: &str,
    ) -> Result<Self, TestError> {
        let hands = TestClock::at(start);
        let home = scratch.home(&hands, zone)?;
        let asked = add_lamp(&home)?;
        let calendars = Calendars::start(config, home.clone()).await?;
        add_rules(&home, rules)?;
        Ok(Self {
            home,
            hands,
            calendars,
            asked,
            scratch,
        })
    }

    pub fn state(&self, entity_id: &str) -> String {
        state(&self.home, entity_id)
    }

    pub fn attribute(&self, entity_id: &str, name: &str) -> Value {
        let state = self.home.states().get(entity_id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    /// The name of the event that `entity_id` shows.
    pub fn message(&self, entity_id: &str) -> String {
        let message = self.attribute(entity_id, "message");
        message.as_str().unwrap_or("none").to_owned()
    }

    /// Waits until `entity_id` shows this state and event.
    pub async fn until(&self, entity_id: &str, state: &str, message: &str) -> TestResult {
        let is_so = || self.state(entity_id) == state && self.message(entity_id) == message;
        until(is_so).await.map_err(|error| {
            let (state, message) = (self.state(entity_id), self.message(entity_id));
            format!("{entity_id} is {state} with {message}: {error}").into()
        })
    }

    /// When the lamp is asked for something next.
    pub async fn asked_at(&mut self) -> Result<OffsetDateTime, TestError> {
        let asked = within(self.asked.recv()).await?;
        Ok(asked.ok_or("the home has ended")?.1)
    }

    /// Everything stops, in the right order, and nothing was asked of the lamp
    /// that no test has looked at.
    pub async fn stop(mut self) -> Result<Scratch, TestError> {
        self.calendars.stop().await;
        self.home.stop().await?;
        assert!(self.asked.try_recv().is_err(), "the lamp was asked again");
        Ok(self.scratch)
    }
}

pub fn state(home: &Home, entity_id: &str) -> String {
    let state = home.states().get(entity_id);
    state.map_or_else(|| "none".to_owned(), |state| state.state)
}

/// What a server answers to the head of a request.
type Answers = dyn Fn(&str) -> Vec<u8> + Send + Sync;

/// A web server on this computer.
pub struct Server {
    port: u16,
    /// The heads of all requests, in small letters.
    pub requests: Arc<Mutex<Vec<String>>>,
    /// How many answers nobody has read to the end.
    pub cut_off: Arc<AtomicU32>,
    answers: Arc<Mutex<Arc<Answers>>>,
    task: JoinHandle<()>,
}

impl Server {
    pub async fn new(
        answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    ) -> Result<Self, TestError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let requests = Arc::<Mutex<Vec<String>>>::default();
        let answers: Arc<Mutex<Arc<Answers>>> = Arc::new(Mutex::new(Arc::new(answer)));
        let cut_off = Arc::<AtomicU32>::default();
        let (noted, given, count) = (requests.clone(), answers.clone(), cut_off.clone());
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (noted, given, count) = (noted.clone(), given.clone(), count.clone());
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let Ok(byte) = stream.read_u8().await else {
                            return;
                        };
                        head.push(byte);
                    }
                    let head = String::from_utf8_lossy(&head).to_lowercase();
                    let answer = given.lock().unwrap_or_else(PoisonError::into_inner).clone();
                    let answer = answer(&head);
                    noted
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(head);
                    if stream.write_all(&answer).await.is_err() {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        Ok(Self {
            port,
            requests,
            cut_off,
            answers,
            task,
        })
    }

    pub fn address(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// From now on it answers in another way.
    pub fn answer(&self, answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) {
        *self.answers.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(answer);
    }

    pub fn count(&self) -> usize {
        self.requests.lock().map_or(0, |requests| requests.len())
    }

    /// The head of the last request.
    pub fn last(&self) -> String {
        let last = self.requests.lock().map(|all| all.last().cloned());
        last.ok().flatten().unwrap_or_default()
    }

    pub async fn until_asked(&self, count: usize) -> TestResult {
        until(|| self.count() >= count)
            .await
            .map_err(|error| format!("asked {} times: {error}", self.count()).into())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// An answer with `status`, some `headers` and `body`.
pub fn reply(status: &str, headers: &str, body: &str) -> Vec<u8> {
    let length = body.len();
    let headers = headers.replace('\n', "\r\n");
    format!("HTTP/1.1 {status}\r\n{headers}content-length: {length}\r\n\r\n{body}").into_bytes()
}

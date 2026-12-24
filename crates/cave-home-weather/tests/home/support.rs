// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home with a clock of the test, a web server, and a
//! forecast that was made up here.
//!
//! The clock also goes on by itself, as fast as a real one, so nothing here
//! depends on a single second.

use cave_home_automation::place::Place;
use cave_home_automation::rules::from_text;
use cave_home_hub::{
    BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity, TestClock,
};
use cave_home_weather::{Contact, Weather, WeatherConfig};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::{Rfc2822, Rfc3339};
use time::macros::datetime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

pub const HOME: &str = "weather.home";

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
        let name = format!("cave-home-weather-test-{}-{number}", std::process::id());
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

/// A Tuesday in January.
pub const MORNING: OffsetDateTime = datetime!(2027-01-05 6:00 UTC);

/// Where the home is, to the metre: a square in Oslo.
pub fn oslo() -> Result<Place, TestError> {
    Ok(Place::new(59.913_868, 10.752_245, 23.0)?)
}

pub fn istanbul() -> Result<Place, TestError> {
    Ok(Place::new(41.012_345, 28.976_543, 40.0)?)
}

/// One hour of a forecast: when it begins, its symbol, and how much it rains.
pub type Hour = (OffsetDateTime, &'static str, f64);

/// `count` hours from `start` on. It is one degree warmer in each.
pub fn hours(start: OffsetDateTime, count: u32, symbol: &'static str) -> Vec<Hour> {
    let hour = |hour: u32| (start + time::Duration::hours(hour.into()), symbol, 0.0);
    (0..count).map(hour).collect()
}

/// An answer in the form of MET Norway with these `hours`.
pub fn forecast(hours: &[Hour]) -> String {
    let entry = |(degrees, (at, symbol, rain)): (i32, &Hour)| {
        json!({
            "time": at.format(&Rfc3339).unwrap_or_default(),
            "data": {
                "instant": { "details": {
                    "air_temperature": degrees,
                    "relative_humidity": 80.4,
                    "wind_speed": 2.5,
                } },
                "next_1_hours": {
                    "summary": { "symbol_code": symbol },
                    "details": { "precipitation_amount": rain },
                },
            },
        })
    };
    let entries: Vec<Value> = (0..).zip(hours).map(entry).collect();
    json!({ "type": "Feature", "properties": { "timeseries": entries } }).to_string()
}

/// The headers of an answer from `date` that holds for so many `minutes`.
pub fn holds(date: OffsetDateTime, minutes: i64) -> String {
    let text = |at: OffsetDateTime| {
        let text = at.format(&Rfc2822).unwrap_or_default();
        text.replace("+0000", "GMT")
    };
    let (date, expires) = (text(date), text(date + time::Duration::minutes(minutes)));
    format!("Date: {date}\nExpires: {expires}\n")
}

/// The usual answer: a whole day of `symbol` from the morning on.
pub fn good(symbol: &'static str) -> Vec<u8> {
    let headers = holds(MORNING, 30) + "Last-Modified: Tue, 05 Jan 2027 05:40:00 GMT\n";
    reply("200 OK", &headers, &forecast(&hours(MORNING, 24, symbol)))
}

/// `body` as it is sent when it is packed.
pub fn packed(body: &str) -> Result<Vec<u8>, TestError> {
    let mut packed = GzEncoder::new(Vec::new(), Compression::default());
    packed.write_all(body.as_bytes())?;
    let packed = packed.finish()?;
    let length = packed.len();
    let head =
        format!("HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {length}\r\n\r\n");
    Ok([head.as_bytes(), &packed].concat())
}

/// What the skylight was asked for, and when, by the clock of the home.
pub type Asked = UnboundedReceiver<(Command, OffsetDateTime)>;

struct Skylight {
    home: Home,
    asked: UnboundedSender<(Command, OffsetDateTime)>,
}

impl Control for Skylight {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.asked.send((command, self.home.clock().now()));
        Box::pin(async move {
            noted.map_err(|_| ControlError::Unreachable("the test is over".to_owned()))
        })
    }
}

fn add_skylight(home: &Home) -> Result<Asked, TestError> {
    let (sender, asked) = unbounded_channel();
    let skylight = NewEntity {
        platform: "test".to_owned(),
        unique_id: "1".to_owned(),
        domain: "cover".to_owned(),
        name: "Skylight".to_owned(),
        device: None,
    };
    let control = Skylight {
        home: home.clone(),
        asked: sender,
    };
    home.add_entity(skylight, Some(Arc::new(control)))?;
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

/// Whom the service can reach.
pub fn contact() -> Result<Contact, TestError> {
    Ok(Contact::new("ada@home.example.org")?)
}

/// A home at work.
pub struct Rig {
    pub home: Home,
    pub hands: TestClock,
    pub weather: Weather,
    pub asked: Asked,
    // Behind the home, which has files in it.
    pub scratch: Scratch,
}

impl Rig {
    /// A home in Oslo, where it is six in Greenwich, that asks `server`.
    pub async fn new(server: &Server) -> Result<Self, TestError> {
        Self::with(Scratch::new()?, (MORNING, "UTC"), server, oslo()?, "[]").await
    }

    /// The same at another `place`, with the skylight `cover.skylight` and the
    /// rules in `rules`.
    pub async fn with(
        scratch: Scratch,
        (start, zone): (OffsetDateTime, &str),
        server: &Server,
        place: Place,
        rules: &str,
    ) -> Result<Self, TestError> {
        let hands = TestClock::at(start);
        let home = scratch.home(&hands, zone)?;
        let asked = add_skylight(&home)?;
        let config = WeatherConfig {
            contact: contact()?,
            place: Some(place),
            service: server.address("/complete"),
        };
        let weather = Weather::start(config, home.clone()).await?;
        add_rules(&home, rules)?;
        Ok(Self {
            home,
            hands,
            weather,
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

    /// Waits until `weather.home` is `state`.
    pub async fn until(&self, state: &str) -> TestResult {
        let is_so = || self.state(HOME) == state;
        until(is_so).await.map_err(|error| {
            let now = self.state(HOME);
            format!("the weather is {now} and not {state}: {error}").into()
        })
    }

    /// The answer of `weather.get_forecasts` for `weather.home`.
    pub async fn forecast(&self, kind: &str) -> Result<Vec<Value>, TestError> {
        let answer = self.ask(json!({ "entity_id": HOME, "type": kind })).await?;
        let forecast = answer[HOME]["forecast"].as_array().cloned();
        Ok(forecast.ok_or_else(|| format!("no forecast in {answer}"))?)
    }

    pub async fn ask(&self, data: Value) -> Result<Value, TestError> {
        let services = self.home.services();
        let answer = services
            .call("weather", "get_forecasts", Some(data), None, true)
            .await?;
        Ok(answer.ok_or("no answer")?)
    }

    /// When the skylight is asked for something next.
    pub async fn asked_at(&mut self) -> Result<OffsetDateTime, TestError> {
        let asked = within(self.asked.recv()).await?;
        Ok(asked.ok_or("the home has ended")?.1)
    }

    /// Everything stops, in the right order, and nothing was asked of the skylight
    /// that no test has looked at.
    pub async fn stop(mut self) -> Result<Scratch, TestError> {
        self.weather.stop().await;
        self.home.stop().await?;
        assert!(
            self.asked.try_recv().is_err(),
            "the skylight was asked again"
        );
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
        let (noted, given) = (requests.clone(), answers.clone());
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (noted, given) = (noted.clone(), given.clone());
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
                    let _ = stream.write_all(&answer).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Ok(Self {
            port,
            requests,
            answers,
            task,
        })
    }

    pub fn address(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// From now on there is no internet.
    pub fn stop(&self) {
        self.task.abort();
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

// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home in a folder of its own, with robots in it.

use super::super::http::Limits;
use super::super::link::Pace;
use super::super::{Address, RobotConfig, SignIn, Status, VacuumConfig, Vacuums};
use super::robot::TestRobot;
use cave_home_hub::{Clock, Event, Home, HomeConfig, ListenerHandle};
use cave_home_mqtt::runtime::Server;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::DefaultGuard;
use tracing::{Level, Metadata, Subscriber};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    let done = timeout(WAIT, step).await;
    done.map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// The pace of the tests: pauses are short. The limits for an answer are as in
/// a home, so that a busy computer is not taken for a robot that is away.
pub fn pace() -> Pace {
    Pace {
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(200),
        settling: Duration::from_millis(20),
        ..Pace::default()
    }
}

/// The same with little patience.
pub fn impatient() -> Pace {
    let limits = Limits {
        connect: Duration::from_millis(300),
        answer: Duration::from_millis(300),
        map: Duration::from_millis(600),
        quiet: Duration::from_millis(300),
    };
    Pace { limits, ..pace() }
}

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        /// Tells the folders of one test process apart.
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-vacuum-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn robot_at(robot: &TestRobot) -> Result<RobotConfig, TestError> {
    Ok(RobotConfig {
        address: Address::parse(&robot.address.to_string())?,
        sign_in: None,
    })
}

/// The settings of a home with this robot.
pub fn with_robot(robot: &TestRobot) -> Result<VacuumConfig, TestError> {
    Ok(VacuumConfig {
        robots: vec![robot_at(robot)?],
        ..VacuumConfig::default()
    })
}

pub fn password(password: &str) -> SignIn {
    SignIn {
        name: "robbie".to_owned(),
        password: password.to_owned(),
    }
}

/// A home that runs, with its robots.
pub struct House {
    scratch: Scratch,
    pub home: Home,
    vacuums: Option<Vacuums>,
}

impl House {
    /// The clock of the home shows the time in Istanbul, three hours ahead of
    /// UTC in every season.
    fn home(scratch: &Scratch) -> Result<Home, TestError> {
        let config = HomeConfig {
            data_dir: scratch.0.clone(),
        };
        let clock = Clock::system().in_zone("Europe/Istanbul")?;
        Ok(Home::prepare(config)?.with_clock(clock).start())
    }

    pub fn empty() -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        Ok(Self {
            home: Self::home(&scratch)?,
            scratch,
            vacuums: None,
        })
    }

    pub fn start(config: VacuumConfig) -> Result<Self, TestError> {
        Self::start_at(config, pace())
    }

    pub fn start_at(config: VacuumConfig, pace: Pace) -> Result<Self, TestError> {
        let mut house = Self::empty()?;
        house.start_robots(config, pace)?;
        Ok(house)
    }

    pub fn start_robots(&mut self, config: VacuumConfig, pace: Pace) -> TestResult {
        self.vacuums = Some(Vacuums::start_at(config, &self.home, None, pace)?);
        Ok(())
    }

    /// Bring the robots at `broker` in as well.
    pub async fn listen(
        &mut self,
        config: VacuumConfig,
        broker: &Server,
        pace: Pace,
    ) -> TestResult {
        let client = broker.local_client("valetudo").await?;
        let vacuums = Vacuums::start_at(config, &self.home, Some(client), pace)?;
        self.vacuums = Some(vacuums);
        Ok(())
    }

    pub fn vacuums(&self) -> Result<&Vacuums, TestError> {
        self.vacuums.as_ref().ok_or_else(|| "no robots".into())
    }

    pub async fn stop_vacuums(&mut self) -> TestResult {
        if let Some(vacuums) = self.vacuums.take() {
            within("the stop of the robots", vacuums.stop()).await?;
        }
        Ok(())
    }

    pub fn drop_robots(&mut self) {
        self.vacuums = None;
    }

    pub async fn stop(mut self) -> TestResult {
        self.stop_vacuums().await?;
        within("the stop of the home", self.home.stop()).await??;
        Ok(())
    }

    /// Stop everything, and start the home again without robots.
    pub async fn restart(mut self) -> Result<Self, TestError> {
        self.stop_vacuums().await?;
        within("the stop of the home", self.home.stop()).await??;
        Ok(Self {
            home: Self::home(&self.scratch)?,
            scratch: self.scratch,
            vacuums: None,
        })
    }

    pub fn state(&self, entity_id: &str) -> Option<String> {
        let state = self.home.states().get(entity_id);
        state.map(|state| state.state)
    }

    /// The attributes of `entity_id` without its name.
    pub fn attributes(&self, entity_id: &str) -> Value {
        let state = self.home.states().get(entity_id);
        json!(state.map(|state| {
            let mut attributes = state.attributes;
            attributes.remove("friendly_name");
            attributes
        }))
    }

    /// Every entity and its state.
    pub fn shown(&self) -> Vec<(String, String)> {
        let states = self.home.states().all(None).into_iter();
        states.map(|state| (state.entity_id, state.state)).collect()
    }

    /// Wait until `is_so`.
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
        let waited = within(what, async {
            while !is_so(self) {
                // Not everything that a test waits for is an event.
                let _ = timeout(Duration::from_millis(20), news.notified()).await;
            }
        });
        waited
            .await
            .map_err(|error| format!("{error}; the home has {:?}", self.shown()).into())
    }

    pub async fn until_it_is(&self, entity_id: &str, state: &str) -> TestResult {
        let is_it = |house: &Self| house.state(entity_id).as_deref() == Some(state);
        self.until(&format!("{entity_id} is {state}"), is_it).await
    }

    /// Wait until the first address in the settings is like this.
    pub async fn until_status(&self, status: Status) -> TestResult {
        let is_it = |house: &Self| {
            let statuses = house.vacuums.as_ref().map(Vacuums::statuses);
            statuses.is_some_and(|list| list.first().is_some_and(|(_, now)| *now == status))
        };
        self.until(&format!("the address is {status:?}"), is_it)
            .await
    }

    /// Call a service of the home for `entity_id`, with more in `data`.
    pub async fn call(&self, service: &str, entity_id: &str, mut data: Value) -> TestResult {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        data["entity_id"] = json!(entity_id);
        let services = self.home.services();
        let call = services.call(domain, service, Some(data), None, false);
        within("the call of a service", call).await??;
        Ok(())
    }

    /// The error of a call that has to fail.
    pub async fn refusal(
        &self,
        service: &str,
        entity_id: &str,
        data: Value,
    ) -> Result<String, TestError> {
        match self.call(service, entity_id, data).await {
            Ok(()) => Err(format!("{service} has worked").into()),
            Err(error) => Ok(error.to_string()),
        }
    }
}

/// The states that `entity_id` gets from now on.
pub struct Changes {
    changes: UnboundedReceiver<(String, String)>,
    _listening: ListenerHandle,
}

impl Changes {
    pub fn of(home: &Home) -> Self {
        Self::told_by(home, "state_changed")
    }

    /// The states that are reported once more and are the same as before.
    pub fn repeated(home: &Home) -> Self {
        Self::told_by(home, "state_reported")
    }

    fn told_by(home: &Home, event_type: &str) -> Self {
        let (sender, changes) = unbounded_channel();
        let note = move |event: &Event| {
            let text = |value: &Value| value.as_str().unwrap_or("gone").to_owned();
            let entity_id = text(&event.data["entity_id"]);
            let _ = sender.send((entity_id, text(&event.data["new_state"]["state"])));
        };
        Self {
            changes,
            _listening: home.bus().async_listen_dyn(event_type, Arc::new(note)),
        }
    }

    pub fn so_far(&mut self, entity_id: &str) -> Vec<String> {
        let changes = std::iter::from_fn(|| self.changes.try_recv().ok());
        changes
            .filter(|(id, _)| id == entity_id)
            .map(|(_, state)| state)
            .collect()
    }
}

/// What the thread of a test writes to the log.
#[derive(Clone, Default)]
pub struct Log(Arc<parking_lot::Mutex<Vec<String>>>);

impl Log {
    /// Everything from now on, for as long as the second one lives.
    pub fn listen() -> (Self, DefaultGuard) {
        let log = Self::default();
        let listening = tracing::subscriber::set_default(log.clone());
        (log, listening)
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.lock().clone()
    }
}

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        about.target() == "cave_home_vacuum" && *about.level() <= Level::WARN
    }
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        self.0.lock().push(line.0);
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home with a clock that is turned, and what happens
//! in it.

use cave_home_automation::rules;
use cave_home_helpers::{Config, Helpers, Text};
use cave_home_hub::{Clock, Event, Home, HomeConfig, ListenerHandle, TestClock};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use time::macros::datetime;
use tokio::time::{sleep, timeout};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("not within {} seconds", WAIT.as_secs()).into())
}

/// Wait until `is_so`, or say what was waited for.
pub async fn until(what: &str, is_so: impl Fn() -> bool + Send + Sync) -> TestResult {
    let wait = async {
        while !is_so() {
            sleep(Duration::from_millis(2)).await;
        }
    };
    within(wait)
        .await
        .map_err(|error| format!("{what}: {error}").into())
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-helpers-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Start a home that has its data in this folder and goes by `clock`.
    pub fn home(&self, clock: Clock) -> Result<Home, TestError> {
        let config = HomeConfig {
            data_dir: self.0.clone(),
        };
        Ok(Home::prepare(config)?.with_clock(clock).start())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A clock that begins on a Monday morning, long ago.
pub fn monday() -> TestClock {
    TestClock::at(datetime!(2025-03-03 10:00 UTC))
}

pub fn config(text: &str) -> Result<Config, TestError> {
    let read = Config::read(&[Text::configuration("configuration.yaml", text)]);
    read.map_err(|problems| {
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        problems.join("\n").into()
    })
}

/// A home with helpers.
pub struct Lived {
    pub home: Home,
    pub helpers: Helpers,
    pub hands: TestClock,
    pub heard: Heard,
    pub scratch: Scratch,
}

impl Lived {
    pub fn new(text: &str) -> Result<Self, TestError> {
        Self::with(text, monday(), Scratch::new()?)
    }

    pub fn with(text: &str, hands: TestClock, scratch: Scratch) -> Result<Self, TestError> {
        Self::of(config(text)?, hands, scratch)
    }

    fn of(config: Config, hands: TestClock, scratch: Scratch) -> Result<Self, TestError> {
        let home = scratch.home(hands.clock())?;
        let heard = Heard::of(&home);
        let helpers = Helpers::start(config, &home)?;
        Ok(Self {
            home,
            helpers,
            hands,
            heard,
            scratch,
        })
    }

    /// Stop everything, and start it again with `text` after `time`.
    pub async fn restart(self, text: &str, time: Duration) -> Result<Self, TestError> {
        self.helpers.stop().await?;
        self.home.stop().await?;
        self.hands.pass(time);
        Self::with(text, self.hands, self.scratch)
    }

    /// The same with a configuration that is there already, and at once.
    pub async fn restart_with(self, config: Config) -> Result<Self, TestError> {
        self.helpers.stop().await?;
        self.home.stop().await?;
        Self::of(config, self.hands, self.scratch)
    }

    pub async fn stop(self) -> TestResult {
        self.helpers.stop().await?;
        self.home.stop().await?;
        Ok(())
    }

    pub async fn call(&self, service: &str, data: Value) -> Result<Option<Value>, TestError> {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        let services = self.home.services();
        let answers = domain == "schedule";
        let call = services.call(domain, service, Some(data), None, answers);
        Ok(within(call).await??)
    }

    /// Have the home do what is written in an `automations.yaml`.
    pub fn rules(&self, text: &str) -> TestResult {
        let read = rules::from_text(text).map_err(|problems| problems[0].to_string())?;
        for rule in read.rules {
            self.home.automations().add(rule.config)?;
        }
        Ok(())
    }

    pub fn state(&self, id: &str) -> Option<String> {
        self.home.states().get(id).map(|state| state.state)
    }

    pub fn attribute(&self, id: &str, name: &str) -> Value {
        let state = self.home.states().get(id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or_default()
    }

    pub async fn becomes(&self, id: &str, state: &str) -> TestResult {
        let is_so = || self.state(id).as_deref() == Some(state);
        let done = until(&format!("{id} is {state}"), is_so).await;
        done.map_err(|error| format!("{error}, but {:?}", self.state(id)).into())
    }
}

/// The events of the timers and scripts of a home.
pub struct Heard {
    events: Arc<Mutex<Vec<(String, Value)>>>,
    _listening: ListenerHandle,
}

impl Heard {
    pub fn of(home: &Home) -> Self {
        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let heard = events.clone();
        let listener = move |event: &Event| {
            if event.event_type.starts_with("timer.") || event.event_type == "script_started" {
                let event = (event.event_type.clone(), event.data.clone());
                heard.lock().push(event);
            }
        };
        Self {
            events,
            _listening: home.bus().async_listen_dyn("*", Arc::new(listener)),
        }
    }

    /// What has been heard since the last look.
    pub fn take(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.events.lock())
    }

    pub fn has(&self, event: &str) -> bool {
        self.events.lock().iter().any(|(heard, _)| heard == event)
    }
}

pub fn for_entity(id: &str) -> Value {
    json!({ "entity_id": id })
}

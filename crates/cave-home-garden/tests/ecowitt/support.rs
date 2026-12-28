// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home in a folder of its own, and the answers of Home
//! Assistant (`tests/tools/ecowitt.py`).

use cave_home_garden::ecowitt::{Heard, Listener, Stations, StationsConfig};
use cave_home_hub::{Clock, Event, Home, HomeConfig};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(30);

/// A new, empty folder, removed when the test is over.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-garden-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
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

/// A running home that listens to weather stations.
pub struct Hub {
    pub home: Home,
    pub stations: Stations,
    /// Whoever has the address.
    pub ear: Listener,
    config: StationsConfig,
    scratch: Scratch,
}

impl Hub {
    pub fn new() -> Result<Self, TestError> {
        Self::with(StationsConfig::default())
    }

    pub fn with(config: StationsConfig) -> Result<Self, TestError> {
        Self::start(config, Scratch::new()?)
    }

    fn start_with(
        clock: Clock,
        config: StationsConfig,
        scratch: Scratch,
    ) -> Result<Self, TestError> {
        let data_dir = scratch.0.clone();
        let home = Home::prepare(HomeConfig { data_dir })?;
        let home = home.with_clock(clock).start();
        let stations = Stations::start(config.clone(), &home);
        Ok(Self {
            ear: stations.listener(),
            stations,
            home,
            config,
            scratch,
        })
    }

    fn start(config: StationsConfig, scratch: Scratch) -> Result<Self, TestError> {
        Self::start_with(Clock::system(), config, scratch)
    }

    pub fn by_the_clock(config: StationsConfig, clock: Clock) -> Result<Self, TestError> {
        Self::start_with(clock, config, Scratch::new()?)
    }

    /// Stop everything, and start it again with what the home knows.
    pub async fn restart(self) -> Result<Self, TestError> {
        self.stations.stop().await;
        self.home.stop().await?;
        Self::start(self.config, self.scratch)
    }

    pub async fn stop(self) -> TestResult {
        self.stations.stop().await;
        Ok(self.home.stop().await?)
    }

    pub fn hear(&self, fields: &[(&str, &str)]) -> Heard {
        self.ear.hear(&owned(fields))
    }

    pub fn state(&self, id: &str) -> Option<String> {
        Some(self.home.states().get(id)?.state)
    }

    pub async fn until_it_is(&self, id: &str, state: &str) -> TestResult {
        let news = Arc::new(Notify::new());
        let teller = news.clone();
        let hears = Arc::new(move |_: &Event| teller.notify_one());
        let _listening = self.home.bus().async_listen_dyn("*", hears);
        let is_so = async {
            while self.state(id).as_deref() != Some(state) {
                news.notified().await;
            }
        };
        let is_so = timeout(WAIT, is_so).await;
        is_so.map_err(|_| format!("{id} is {:?} and not {state}", self.state(id)).into())
    }
}

pub fn owned(fields: &[(&str, &str)]) -> Vec<(String, String)> {
    let fields = fields.iter();
    fields
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

/// One message, and what Home Assistant has made of it.
pub struct Answer {
    pub message: Vec<(String, String)>,
    /// `null` for those of which only the states are written down.
    pub entities: Value,
    pub states: Value,
    pub all: Value,
}

pub fn answers() -> Result<Vec<Answer>, TestError> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ecowitt/answers.json");
    let answers: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let answers = answers.into_iter().map(|all| {
        let message = all["message"].as_object().ok_or("no message")?;
        let message = message
            .iter()
            .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())));
        Ok(Answer {
            message: message
                .collect::<Option<_>>()
                .ok_or("a field without a text")?,
            entities: all["entities"].clone(),
            states: all["states"].clone(),
            all,
        })
    });
    answers.collect()
}

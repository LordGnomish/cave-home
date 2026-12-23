// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home in a folder of its own, with the adapter.

use crate::controller::{Controller, PASSWORD};
use cave_home_hub::{Clock, Event, HassError, Home, HomeConfig};
use cave_home_water::opensprinkler::{
    ControllerSettings, OpenSprinkler, OpenSprinklerConfig, Pace, Password, Trouble,
};
use serde_json::{Value, json};
use std::future::Future;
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

pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-water-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Short pauses, and as much time for an answer as in a home.
pub fn quick() -> Pace {
    Pace {
        look: Duration::from_millis(30),
        soon: Duration::from_millis(10),
        settings: Duration::from_millis(60),
        first_pause: Duration::from_millis(10),
        longest_pause: Duration::from_millis(80),
        wrong_password: Duration::from_millis(100),
        ..Pace::default()
    }
}

/// The same for a controller that says nothing: nobody waits long for it.
pub fn impatient() -> Pace {
    Pace {
        answer: Duration::from_millis(300),
        ..quick()
    }
}

/// The settings for `controller` and its password.
pub fn told(controller: &Controller) -> Result<ControllerSettings, TestError> {
    let mut settings = ControllerSettings::new(controller.address()?);
    settings.password = Some(Password::new(PASSWORD));
    Ok(settings)
}

/// A running home with the adapter.
pub struct Hub {
    pub home: Home,
    pub adapter: Option<OpenSprinkler>,
    pub config: OpenSprinklerConfig,
    pub scratch: Scratch,
}

impl Hub {
    pub fn with(controller: &Controller) -> Result<Self, TestError> {
        Self::set_up(vec![told(controller)?], quick())
    }

    pub fn set_up(controllers: Vec<ControllerSettings>, pace: Pace) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let config = OpenSprinklerConfig {
            controllers,
            pace,
            memory: Some(scratch.path().join("opensprinkler.json")),
            ..OpenSprinklerConfig::default()
        };
        Self::start(config, scratch)
    }

    pub fn start(config: OpenSprinklerConfig, scratch: Scratch) -> Result<Self, TestError> {
        Self::start_with(Clock::system(), config, scratch)
    }

    /// The same, by this clock.
    pub fn start_with(
        clock: Clock,
        config: OpenSprinklerConfig,
        scratch: Scratch,
    ) -> Result<Self, TestError> {
        let data_dir = scratch.path().to_owned();
        let home = Home::prepare(HomeConfig { data_dir })?;
        let home = home.with_clock(clock).start();
        let adapter = Some(OpenSprinkler::start(config.clone(), &home)?);
        Ok(Self {
            home,
            adapter,
            config,
            scratch,
        })
    }

    pub async fn stop_adapter(&mut self) -> TestResult {
        let adapter = self.adapter.take().ok_or("there is no adapter")?;
        within("the stop of the adapter", adapter.stop()).await
    }

    /// Stop both, and start them again with what they know.
    pub async fn restart(mut self) -> Result<Self, TestError> {
        self.stop_adapter().await?;
        within("the stop of the home", self.home.stop()).await??;
        let Self {
            config, scratch, ..
        } = self;
        Self::start(config, scratch)
    }

    pub async fn stop(mut self) -> TestResult {
        if self.adapter.is_some() {
            self.stop_adapter().await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        Ok(())
    }

    pub fn state(&self, id: &str) -> Option<String> {
        Some(self.home.states().get(id)?.state)
    }

    /// One attribute of `id`, `null` if there is none.
    pub fn attribute(&self, id: &str, name: &str) -> Value {
        let state = self.home.states().get(id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    /// Every entity and its state.
    pub fn shown(&self) -> Vec<(String, String)> {
        let states = self.home.states().all(None).into_iter();
        let mut shown: Vec<_> = states.map(|one| (one.entity_id, one.state)).collect();
        shown.sort();
        shown
    }

    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn(&Self) -> bool + Send + Sync,
    ) -> TestResult {
        let news = Arc::new(Notify::new());
        let teller = news.clone();
        let hears = Arc::new(move |_: &Event| teller.notify_one());
        let _listening = self.home.bus().async_listen_dyn("*", hears);
        within(what, async {
            while !is_so(self) {
                news.notified().await;
            }
        })
        .await
        .map_err(|error| format!("{error}; the home has {:#?}", self.shown()).into())
    }

    /// Wait until the first garden is in the home with everything it has.
    pub async fn until_it_is_there(&self) -> TestResult {
        let is_there = || {
            let controllers = self.adapter.as_ref().map(OpenSprinkler::controllers);
            let first = controllers.and_then(|all| all.into_iter().next());
            first.is_some_and(|first| first.name.is_some())
        };
        within("the garden", async {
            while !is_there() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .map_err(|error| format!("{error}; it has {:?}", self.trouble()).into())
    }

    pub async fn until_it_is(&self, id: &str, state: &str) -> TestResult {
        self.until_it_is_there().await?;
        let what = format!("{id} is {state}");
        self.until(&what, |hub| hub.state(id).as_deref() == Some(state))
            .await
    }

    pub async fn until_it_has(&self, id: &str, name: &str, value: Value) -> TestResult {
        self.until_it_is_there().await?;
        let what = format!("{id} has {value} for {name}");
        self.until(&what, |hub| hub.attribute(id, name) == value)
            .await
    }

    /// What is the matter with the first controller.
    pub fn trouble(&self) -> Option<Trouble> {
        self.adapter.as_ref()?.controllers().first()?.trouble
    }

    pub async fn until_it_has_trouble(&self, trouble: Trouble) -> TestResult {
        let is_so = async {
            while self.trouble() != Some(trouble) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        within("the trouble", is_so)
            .await
            .map_err(|error| format!("{error}; it has {:?}", self.trouble()).into())
    }

    /// Call a service of the home for `id`, with more in `data`.
    pub async fn call(&self, service: &str, id: &str, mut data: Value) -> Result<(), HassError> {
        data["entity_id"] = json!(id);
        let (domain, name) = service.split_once('.').unwrap_or_default();
        let services = self.home.services();
        let call = services.call(domain, name, Some(data), None, false);
        let answer = within("the call of a service", call).await;
        answer.map_err(|error| HassError::Other(error.to_string()))??;
        Ok(())
    }

    /// The same, and what the caller is told when it does not work.
    pub async fn refused(&self, service: &str, id: &str, data: Value) -> Result<String, TestError> {
        let error = self.call(service, id, data).await.err();
        Ok(error.ok_or("it has worked")?.to_string())
    }
}

/// Wait until the controller was asked for something with `text` in it.
pub async fn until_asked(controller: &Controller, text: &str) -> TestResult {
    let is_so = async {
        while controller.asked(text).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(&format!("the question {text}"), is_so).await
}

// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, a home with a box, and a limit on
//! every wait.

use crate::tahoma::{TOKEN, Tahoma};
use cave_home_cover::somfy::{Pace, Somfy, SomfyConfig, SomfyStatus, Token};
use cave_home_hub::{Home, HomeConfig, TestClock};
use serde_json::{Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use time::OffsetDateTime;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
pub const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    tokio::time::timeout(WAIT, step)
        .await
        .map_err(|_| format!("not within {} seconds", WAIT.as_secs()).into())
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-cover-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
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

pub fn home_in(folder: &Scratch) -> Result<Home, TestError> {
    let data_dir = folder.path().to_owned();
    Ok(Home::start(HomeConfig { data_dir })?)
}

/// The same, a while after its start. A home tells the rules after ten seconds
/// that it has started, and that is not to happen somewhere in a test.
pub async fn started_home_in(folder: &Scratch) -> Result<Home, TestError> {
    let data_dir = folder.path().to_owned();
    let hands = TestClock::at(OffsetDateTime::now_utc());
    let home = Home::prepare(HomeConfig { data_dir })?;
    let home = home.with_clock(hands.clock()).start();
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "homeassistant_started",
        Arc::new(move |_| {
            let _ = tell.send(());
        }),
    );
    hands.pass(Duration::from_secs(10));
    within(told.recv()).await?.ok_or("it has not started")?;
    Ok(home)
}

/// The pace of the tests: short pauses, and long limits where nothing is to
/// happen by itself.
pub fn quick() -> Pace {
    Pace {
        ask: Duration::from_millis(20),
        ask_soon: Duration::from_millis(10),
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(200),
        refused_soon: Duration::from_millis(20),
        refused_patience: Duration::from_millis(100),
        refused_pause: Duration::from_millis(200),
        first_word: WAIT,
        busy_pause: Duration::from_millis(10),
        settle: Duration::from_secs(3600),
        ..Pace::default()
    }
}

/// The settings for `tahoma` and the folder `folder`.
pub fn config(tahoma: &Tahoma, folder: &Scratch, pace: Pace) -> Result<SomfyConfig, TestError> {
    let token = Token::new(TOKEN).ok_or("no token")?;
    let config = SomfyConfig::new(tahoma.address.ip().to_string(), token, folder.path());
    Ok(SomfyConfig {
        port: tahoma.address.port(),
        pace,
        ..config
    })
}

/// A home that is connected with a box.
pub struct House {
    pub tahoma: Tahoma,
    pub home: Home,
    pub somfy: Somfy,
    pub folder: Scratch,
}

impl House {
    /// A home with these devices behind its box.
    pub async fn with(devices: Vec<Value>) -> Result<Self, TestError> {
        Self::set_up(devices, |_| {}).await
    }

    /// The same, with other settings.
    pub async fn set_up(
        devices: Vec<Value>,
        change: impl FnOnce(&mut SomfyConfig),
    ) -> Result<Self, TestError> {
        let tahoma = Tahoma::start(devices).await?;
        let folder = Scratch::new()?;
        let home = started_home_in(&folder).await?;
        let mut config = config(&tahoma, &folder, quick())?;
        change(&mut config);
        let somfy = Somfy::start(&config, &home)?;
        let house = Self {
            tahoma,
            home,
            somfy,
            folder,
        };
        house.until_it_is(SomfyStatus::Connected).await?;
        Ok(house)
    }

    pub async fn stop(self) -> TestResult {
        within(self.somfy.stop()).await?;
        within(self.home.stop()).await??;
        Ok(())
    }

    pub async fn until(&self, what: &str, is_so: impl Fn() -> bool + Sync) -> TestResult {
        until(&self.home, what, is_so).await
    }

    pub async fn until_it_is(&self, status: SomfyStatus) -> TestResult {
        let what = format!("the box is {status:?}");
        self.until(&what, || self.somfy.status() == status).await
    }

    pub async fn until_state(&self, id: &str, expected: &str) -> TestResult {
        let what = format!("{id} is {expected}");
        self.until(&what, || state(&self.home, id) == expected)
            .await
    }

    /// Wait until everything that was said before is in the home.
    pub async fn until_heard(&self) -> TestResult {
        // The answer that is on its way now may be older.
        let before = self.tahoma.asked("events/") + 2;
        self.until("it has asked again", || {
            self.tahoma.asked("events/") > before
        })
        .await
    }

    pub fn state(&self, id: &str) -> String {
        state(&self.home, id)
    }

    pub fn attribute(&self, id: &str, name: &str) -> Value {
        attribute(&self.home, id, name)
    }

    /// Call `domain.service` for `id`, with what else there is in `data`.
    pub async fn call(&self, service: &str, id: &str, data: Value) -> TestResult {
        call(&self.home, service, id, data).await
    }

    /// The same, for a call that has to fail. Returns why it does.
    pub async fn refused(&self, service: &str, id: &str) -> Result<String, TestError> {
        refused(&self.home, service, id).await
    }
}

/// Wait until `is_so`.
pub async fn until(home: &Home, what: &str, is_so: impl Fn() -> bool + Sync) -> TestResult {
    let waiting = async {
        while !is_so() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    within(waiting).await.map_err(|error| {
        let states = home.states().all(None).into_iter();
        let states: Vec<String> = states
            .map(|state| format!("{}={}", state.entity_id, state.state))
            .collect();
        format!("{what}: {error}; {}", states.join(" ")).into()
    })
}

/// The state of `id`, nothing if there is no such entity.
pub fn state(home: &Home, id: &str) -> String {
    let state = home.states().get(id);
    state.map(|state| state.state).unwrap_or_default()
}

pub fn attribute(home: &Home, id: &str, name: &str) -> Value {
    let state = home.states().get(id);
    state
        .and_then(|state| state.attributes.get(name).cloned())
        .unwrap_or_default()
}

pub async fn call(home: &Home, service: &str, id: &str, mut data: Value) -> TestResult {
    let (domain, service) = service.split_once('.').ok_or("no service")?;
    if data.is_null() {
        data = json!({});
    }
    data["entity_id"] = json!(id);
    let services = home.services();
    within(services.call(domain, service, Some(data), None, false)).await??;
    Ok(())
}

pub async fn refused(home: &Home, service: &str, id: &str) -> Result<String, TestError> {
    match call(home, service, id, Value::Null).await {
        Ok(()) => Err(format!("{service} for {id} was taken").into()),
        Err(error) => Ok(error.to_string()),
    }
}

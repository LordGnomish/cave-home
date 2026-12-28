// SPDX-License-Identifier: Apache-2.0
//! What all of these tests need: a home with alarms, and a clock that is turned.

use cave_home_alarm::home::{Alarms, Config, FILE_NAME, PLATFORM, SECTION};
use cave_home_configuration::{Configuration, Findings, Problem};
use cave_home_hub::{Event, HassError, Home, HomeConfig, ListenerHandle, TestClock};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use time::macros::datetime;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

pub const ID: &str = "alarm_control_panel.house";

/// The alarm of most of these tests.
pub const HOUSE: &str = "\
alarm_control_panel:
  - platform: manual
    name: House
    code: \"2580\"
    arming_time: 40
    delay_time: 20
    trigger_time: 100
";

/// A folder of its own for each test, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-alarm-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The file about the alarms.
    pub fn file(&self) -> PathBuf {
        self.0.join(FILE_NAME)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The alarms in the file `text`, or everything that is wrong with it.
pub fn read(text: &str) -> Result<Config, Vec<String>> {
    let told = |problems: Vec<Problem>| -> Vec<String> {
        problems.iter().map(ToString::to_string).collect()
    };
    let error = |error: std::io::Error| vec![error.to_string()];
    let folder = Scratch::new().map_err(error)?;
    std::fs::write(folder.path().join("configuration.yaml"), text).map_err(error)?;
    let file = Configuration::read(folder.path()).map_err(told)?;
    let (mut config, found) = (Config::default(), Findings::default());
    for section in file.unwrap_or_default().sections {
        let node = section.content.map_err(told)?;
        for item in node.items() {
            let platform = item.field("platform").and_then(|one| one.to_text().ok());
            assert_eq!((section.name.as_str(), platform), (SECTION, Some(PLATFORM)));
            config.read(item, &found);
        }
    }
    let (problems, _) = found.finish();
    if problems.is_empty() {
        Ok(config)
    } else {
        Err(told(problems))
    }
}

/// A home with alarms.
pub struct House {
    pub home: Home,
    pub alarms: Alarms,
    pub hands: TestClock,
    pub scratch: Scratch,
    heard: Mutex<Receiver<Event>>,
    _listening: [ListenerHandle; 2],
}

impl House {
    pub fn new(text: &str) -> Result<Self, TestError> {
        let hands = TestClock::at(datetime!(2026-12-24 10:00 UTC));
        Self::with(text, hands, Scratch::new()?)
    }

    pub fn with(text: &str, hands: TestClock, scratch: Scratch) -> Result<Self, TestError> {
        let config = read(text).map_err(|problems| problems.join("\n"))?;
        Self::of(config, hands, scratch)
    }

    pub fn of(config: Config, hands: TestClock, scratch: Scratch) -> Result<Self, TestError> {
        let data_dir = scratch.path().to_owned();
        let home = Home::prepare(HomeConfig { data_dir })?;
        let home = home.with_clock(hands.clock()).start();
        let (sender, heard) = channel();
        let listening = ["state_changed", "manual_alarm_bad_code_attempt"].map(|kind| {
            let sender = sender.clone();
            let hear = move |event: &Event| {
                let _ = sender.send(event.clone());
            };
            home.bus().async_listen_dyn(kind, Arc::new(hear))
        });
        let alarms = Alarms::start(config, &home)?;
        alarms.rules_are_there();
        Ok(Self {
            home,
            alarms,
            hands,
            scratch,
            heard: Mutex::new(heard),
            _listening: listening,
        })
    }

    /// Stop everything, let `time` pass, and start it again.
    pub async fn restart(self, text: &str, time: Duration) -> Result<Self, TestError> {
        let (hands, scratch) = self.leave().await?;
        hands.pass(time);
        Self::with(text, hands, scratch)
    }

    /// Stop everything, and leave what is there without a home.
    pub async fn leave(self) -> Result<(TestClock, Scratch), TestError> {
        self.alarms.stop().await?;
        self.home.stop().await?;
        Ok((self.hands, self.scratch))
    }

    pub async fn ask(&self, service: &str, code: Option<&str>) -> Result<(), HassError> {
        let mut data = json!({ "entity_id": ID });
        if let Some(code) = code {
            data["code"] = json!(code);
        }
        let services = self.home.services();
        let service = format!("alarm_{service}");
        let called = services.call(SECTION, &service, Some(data), None, false);
        called.await.map(drop)
    }

    /// What somebody reads who asks for this.
    pub async fn refuses(&self, service: &str, code: Option<&str>) -> Result<String, TestError> {
        let error = self.ask(service, code).await.err();
        Ok(error.ok_or("it was done")?.to_string())
    }

    pub fn state(&self) -> String {
        let state = self.home.states().get(ID);
        state.map_or_else(|| "nothing".to_owned(), |state| state.state)
    }

    pub fn attribute(&self, name: &str) -> Value {
        let state = self.home.states().get(ID);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or_default()
    }

    /// The states and the events since somebody has asked for this last.
    pub fn heard(&self) -> (Vec<Value>, Vec<Value>) {
        let (states, events) = self
            .heard
            .lock()
            .try_iter()
            .partition::<Vec<Event>, _>(|event| event.event_type == "state_changed");
        let states = states.into_iter().map(|mut event| {
            let mut new = event.data["new_state"].take();
            json!([new["state"].take(), new["attributes"].take()])
        });
        let events = events.into_iter().map(|event| event.data);
        (states.collect(), events.collect())
    }

    /// Wait, and say how it is then.
    pub async fn after(&self, seconds: u64) -> String {
        pause(Duration::from_secs(seconds)).await;
        self.state()
    }

    pub async fn stop(self) -> TestResult {
        self.leave().await.map(drop)
    }
}

/// Wait for `time`, and until everybody has done what is to be done then. The clock
/// of these tests is paused: it goes on when nobody has anything to do.
pub async fn pause(time: Duration) {
    tokio::time::sleep(time).await;
    tokio::time::sleep(Duration::from_millis(1)).await;
}

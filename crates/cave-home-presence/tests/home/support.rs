// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home with a clock of the test and a lamp, and the
//! people in it.
//!
//! The clock also goes on by itself, as fast as a real one, so nothing here
//! depends on a single second.

use cave_home_automation::automation::places::{EVENT_ZONE_ENTERED, EVENT_ZONE_LEFT};
use cave_home_automation::place::Place;
use cave_home_automation::rules::from_text;
use cave_home_hub::{
    BoxFuture, Clock, Command, Control, ControlError, Event, Home, HomeConfig, ListenerHandle,
    NewEntity, TestClock,
};
use cave_home_presence::{Person, Phone, Presence, PresenceConfig, Seen};
use serde_json::Value;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{sleep, timeout};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    let done = timeout(WAIT, step).await;
    done.map_err(|_| format!("not within {} seconds", WAIT.as_secs()).into())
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
        let name = format!("cave-home-presence-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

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

/// What the lamp was asked for, and when, by the clock of the home.
pub type Asked = UnboundedReceiver<(Command, OffsetDateTime)>;

struct Lamp {
    clock: Clock,
    asked: UnboundedSender<(Command, OffsetDateTime)>,
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.asked.send((command, self.clock.now()));
        Box::pin(async move {
            noted.map_err(|_| ControlError::Unreachable("the test is over".to_owned()))
        })
    }
}

/// Sultanahmet Square in Istanbul.
pub fn square() -> Result<Place, TestError> {
    Ok(Place::new(41.01, 28.98, 40.0)?)
}

/// Galata Tower, some two kilometres from there.
pub const TOWER: Seen = Seen::At {
    latitude: 41.0256,
    longitude: 28.9741,
    accuracy: 10.0,
};

/// A family of two with three devices: Ayşe has a phone and a watch, Deniz a
/// phone. Both have agreed to be followed.
pub fn family() -> PresenceConfig {
    let phone = |id: &str, name: &str| Phone::new(id, name);
    let person = |id: &str, name: &str, devices: &[&str]| Person {
        id: id.to_owned(),
        name: name.to_owned(),
        devices: devices.iter().map(|id| (*id).to_owned()).collect(),
        is_followed: true,
    };
    PresenceConfig {
        phones: vec![
            phone("ayse_phone", "Ayşe's phone"),
            phone("ayse_watch", "Ayşe's watch"),
            phone("deniz_phone", "Deniz's phone"),
        ],
        people: vec![
            person(
                "ayse",
                "Ayşe",
                &["device_tracker.ayse_phone", "device_tracker.ayse_watch"],
            ),
            person("deniz", "Deniz", &["device_tracker.deniz_phone"]),
        ],
        ..PresenceConfig::default()
    }
}

/// A home at work.
pub struct Rig {
    pub home: Home,
    pub hands: TestClock,
    pub presence: Presence,
    pub asked: Asked,
    // Behind the home, which has files in it.
    _scratch: Scratch,
}

impl Rig {
    /// A home in `zone`, where it is `start`, with the lamp `light.lamp`,
    /// presence and the rules in `rules`.
    pub fn new(
        (start, zone): (OffsetDateTime, &str),
        config: PresenceConfig,
        rules: &str,
    ) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let hands = TestClock::at(start);
        let home = scratch.home(hands.clock().in_zone(zone)?)?;
        let asked = add_lamp(&home)?;
        let presence = Presence::start(config, home.clone())?;
        add_rules(&home, rules)?;
        Ok(Self {
            home,
            hands,
            presence,
            asked,
            _scratch: scratch,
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

    /// Waits until `entity_id` is in `state`.
    pub async fn until(&self, entity_id: &str, state: &str) -> TestResult {
        until(|| self.state(entity_id) == state)
            .await
            .map_err(|error| format!("{entity_id} is {}: {error}", self.state(entity_id)).into())
    }

    /// Everything stops, in the right order, and nothing was asked of the lamp
    /// that no test has looked at.
    pub async fn stop(mut self) -> TestResult {
        self.presence.stop().await;
        self.home.stop().await?;
        assert_eq!(within(self.asked.recv()).await?, None);
        Ok(())
    }
}

pub fn state(home: &Home, entity_id: &str) -> String {
    let state = home.states().get(entity_id);
    state.map_or_else(|| "none".to_owned(), |state| state.state)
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

pub fn add_lamp(home: &Home) -> Result<Asked, TestError> {
    let (sender, asked) = unbounded_channel();
    let lamp = NewEntity {
        platform: "test".to_owned(),
        unique_id: "1".to_owned(),
        domain: "light".to_owned(),
        name: "Lamp".to_owned(),
        device: None,
    };
    let control = Lamp {
        clock: home.clock().clone(),
        asked: sender,
    };
    home.add_entity(lamp, Some(Arc::new(control)))?;
    Ok(asked)
}

/// A device that another adapter shows, one that knows whether it is in the network
/// and no more.
pub fn add_tablet(home: &Home, name: &str) -> Result<String, TestError> {
    let tablet = NewEntity {
        platform: "unifi".to_owned(),
        unique_id: name.to_owned(),
        domain: "device_tracker".to_owned(),
        name: name.to_owned(),
        device: None,
    };
    Ok(home.add_entity(tablet, None)?)
}

/// Who has come into a zone or gone out of one, by what the bus of the home says.
pub struct Passed {
    lines: Arc<Mutex<Vec<String>>>,
    _listening: [ListenerHandle; 2],
}

impl Passed {
    pub fn listen(home: &Home) -> Self {
        let lines = Arc::<Mutex<Vec<String>>>::default();
        let events = [(EVENT_ZONE_ENTERED, "enter"), (EVENT_ZONE_LEFT, "leave")];
        let listening = events.map(|(event_type, how)| {
            let lines = lines.clone();
            let note = move |event: &Event| {
                let [who, zone] = ["entity_id", "zone"].map(|name| event.data[name].as_str());
                let line = who.zip(zone);
                let line = line.map(|(who, zone)| format!("{who} {how} {zone}"));
                let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
                lines.extend(line);
            };
            home.bus().async_listen_dyn(event_type, Arc::new(note))
        });
        Self {
            lines,
            _listening: listening,
        }
    }

    /// Everybody since the last look, in the order of the alphabet.
    pub fn take(&self) -> Vec<String> {
        let taken = self.lines.lock().map(|mut lines| {
            lines.sort();
            std::mem::take(&mut *lines)
        });
        taken.unwrap_or_default()
    }
}

/// Has the home follow the rules in the text of an automations.yaml.
pub fn add_rules(home: &Home, text: &str) -> TestResult {
    let file = from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    Ok(())
}

/// Waits until the rule `id` has run `times` times and can run again.
pub async fn has_run(home: &Home, id: &str, times: u64) -> TestResult {
    until(|| {
        let rule = home.automations().get(id);
        rule.is_some_and(|rule| rule.run_count == times)
    })
    .await?;
    // A run is counted in its last step. The home has one thread, and what is
    // begun there now comes after that step.
    let (sender, mut done) = unbounded_channel();
    let begin = move |_: &cave_home_hub::Event| {
        let sender = sender.clone();
        tokio::spawn(async move { sender.send(()) });
    };
    let _listening = home.bus().async_listen_dyn("test", Arc::new(begin));
    let origin = cave_home_hub::EventOrigin::Local;
    let context = cave_home_hub::Context::new();
    home.bus().fire_parts("test", Value::Null, origin, context);
    within(done.recv())
        .await?
        .ok_or_else(|| "the home has ended".into())
}

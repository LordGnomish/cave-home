// SPDX-License-Identifier: Apache-2.0
//! What a person has to know and only the log can say: one sentence each time
//! it begins, with the topic and without anything the device has said.

use crate::device::{Device, lamp, wall_switch};
use crate::support::{Hub, Scratch, TestResult, broker, within};
use serde_json::json;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Metadata, Subscriber};

/// What the adapter writes into the log.
#[derive(Clone, Default)]
pub struct Log {
    lines: Arc<Mutex<Vec<String>>>,
    news: Arc<Notify>,
}

impl Log {
    /// The log of this thread, for as long as the guard lives. A test has one
    /// thread, and the adapter runs on it.
    pub fn new() -> (Self, DefaultGuard) {
        let log = Self::default();
        let guard = set_default(log.clone());
        (log, guard)
    }

    pub fn lines(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.clone()
    }

    /// Begin with an empty one.
    pub fn forget(&self) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.clear();
    }

    /// Wait until there are `count` lines, and return the last one.
    pub async fn line(&self, count: usize) -> Result<String, crate::support::TestError> {
        within("a line in the log", async {
            while self.lines().len() < count {
                self.news.notified().await;
            }
        })
        .await?;
        let lines = self.lines();
        assert_eq!(lines.len(), count, "{lines:?}");
        lines.last().cloned().ok_or_else(|| "no line".into())
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("cave_home_devices")
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut sentence = Sentence::default();
        event.record(&mut sentence);
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sentence.0);
        self.news.notify_one();
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// The text of a line.
#[derive(Default)]
struct Sentence(String);

impl Visit for Sentence {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

/// A second lamp, set up from the same instructions.
fn other_lamp() -> Device {
    Device {
        address: "00:00:5E:00:53:0B".to_owned(),
        ..lamp()
    }
}

/// FAQ of the documentation: a common mistake.
#[tokio::test]
async fn two_devices_with_one_topic_are_named_each_time_it_begins() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, broker()).await?;
    let is_anything = |hub: &Hub, expected: &str| {
        let states = hub.home.states().all(None);
        states.iter().any(|state| state.state == expected)
    };
    let mut one = lamp().plug_in(&hub).await?;
    let other = other_lamp().plug_in(&hub).await?;
    hub.listen().await?;
    let line = log.line(1).await?;
    assert_eq!(
        line,
        "two devices have the topic `lamp`, so your home can show only one of them and cannot \
         tell what is said by which; give each of them a topic of its own"
    );
    let there = |hub: &Hub| is_anything(hub, "off");
    hub.until("one of the two", there).await?;

    // One of them has no power for a moment. It is not said again.
    let other = other.unplug().await?;
    hub.until("nobody", |hub| !there(hub)).await?;
    let other = other.plug_in(&hub).await?;
    hub.until("one of the two", there).await?;
    let other = other.unplug().await?;
    hub.until("nobody", |hub| !there(hub)).await?;
    log.line(1).await?;

    // Now there is only one, and it has answered every question alone.
    one.commands_so_far();
    one.reports()?;
    one.is_asked("Status", "2").await?;
    one.press(0)?;
    hub.until("the press", |hub| is_anything(hub, "on")).await?;
    log.line(1).await?;
    // The same mistake again.
    let _other = other.plug_in(&hub).await?;
    assert_eq!(log.line(2).await?, line);
    hub.stop().await
}

/// The home knows a switch for two things. When another device with one output
/// speaks at the same topic, nobody can tell whether the switch has lost one.
#[tokio::test]
async fn what_the_home_knows_of_a_device_stays_while_another_one_speaks_too() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.table", "off").await?;
    hub.until_it_is("switch.sofa", "on").await?;
    let mut switch = switch.unplug().await?;
    hub.until_it_is("switch.sofa", "unavailable").await?;
    hub.stop().await?;

    let mut hub = Hub::without_adapter(&scratch, broker()).await?;
    switch.is_taciturn = true;
    let _switch = switch.plug_in(&hub).await?;
    let mut lamp = Device {
        topic: "wall".to_owned(),
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.listen().await?;
    log.line(1).await?;
    lamp.is_asked("Status", "11").await?;
    lamp.press(0)?;
    hub.until("the press", |hub| {
        let states = hub.home.states().all(None);
        states.iter().any(|state| state.state == "on")
    })
    .await?;
    let ids = hub.ids();
    for id in ["switch.sofa", "switch.table"] {
        assert!(
            ids.iter().any(|known| known == id),
            "{id} is not in {ids:?}"
        );
    }
    hub.stop().await
}

/// Some devices do not say their address, those on a wire for one. They can
/// never be shown, and nobody would know why.
#[tokio::test]
async fn a_device_that_does_not_say_who_it_is_is_named_once() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut wired = Device {
        address: "00:00:00:00:00:00".to_owned(),
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    assert_eq!(
        log.line(1).await?,
        "the device with the topic `lamp` does not say which device it is, by its MAC address, so \
         your home cannot show it"
    );
    for _ in 0..3 {
        wired.reports()?;
    }
    hub.says("cmnd/lamp/POWER1", "1").await?;
    wired.command().await?;
    let _other = Device {
        topic: "other".to_owned(),
        ..other_lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    assert_eq!(hub.ids(), ["switch.reading_lamp"]);
    log.line(1).await?;
    hub.stop().await
}

/// Somebody switches a lamp off at the wall, and later another device comes.
/// The page says that the lamp does not respond, and that is all there is to
/// say.
#[tokio::test]
async fn a_lamp_that_is_only_switched_off_is_no_line() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    let lamp = lamp.unplug().await?;
    hub.until_it_is("switch.reading_lamp", "unavailable")
        .await?;
    let _switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.sofa", "on").await?;
    assert_eq!(log.lines(), [""; 0]);
    let _lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    assert_eq!(log.lines(), [""; 0]);
    hub.stop().await
}

/// A lamp has no time for a goodbye when somebody switches it off at the wall,
/// and the broker notices that after three quarters of a minute. What the home
/// wants of the lamp until then goes nowhere, and nobody has said so.
#[tokio::test]
async fn what_a_lamp_has_not_answered_when_it_goes_is_a_line() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let id = "switch.reading_lamp";
    let dark = Device {
        obeys: false,
        ..lamp()
    };
    let mut lamp = dark.plug_in(&hub).await?;
    hub.until_it_is(id, "off").await?;
    // As the household calls it, and not as the lamp does.
    hub.home.entities().rename(id, Some("Worktop"))?;
    // It has said everything it was asked for, and then something by itself.
    lamp.is_asked("Status", "11").await?;
    lamp.is_asked("Status", "5").await?;
    lamp.says("stat/lamp/POWER", "ON")?;
    hub.until_it_is(id, "on").await?;
    for service in ["switch.turn_off", "switch.toggle"] {
        hub.call(service, id, json!({})).await?;
        lamp.command().await?;
    }
    let lamp = lamp.unplug().await?;
    assert_eq!(
        log.line(1).await?,
        "the connection to `switch.reading_lamp` (Worktop) was lost before it answered what it \
         was told last, so that may not have happened; check that it has power"
    );
    hub.until_it_is(id, "unavailable").await?;

    // One that has done what it was told, and one that was told nothing.
    let lamp = Device {
        obeys: true,
        ..lamp
    };
    let lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(id, "off").await?;
    hub.call("switch.turn_on", id, json!({})).await?;
    hub.until_it_is(id, "on").await?;
    let lamp = lamp.unplug().await?;
    hub.until_it_is(id, "unavailable").await?;
    let lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(id, "on").await?;
    lamp.unplug().await?;
    hub.until_it_is(id, "unavailable").await?;
    log.line(1).await?;
    hub.stop().await
}

/// A lamp that has said goodbye to the broker cannot be told anything, and
/// whoever wants something of it learns that at once. When the home notices that
/// it has gone, there is nothing more to say.
#[tokio::test]
async fn what_was_refused_at_once_is_no_line() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let id = "switch.reading_lamp";
    let mut lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(id, "off").await?;
    // It has said everything it was asked for, and then something by itself.
    lamp.is_asked("Status", "11").await?;
    lamp.is_asked("Status", "5").await?;
    lamp.press(0)?;
    hub.until_it_is(id, "on").await?;
    lamp.leaves().await?;
    assert!(hub.call("switch.turn_off", id, json!({})).await.is_err());
    hub.says("tele/lamp/LWT", "Offline").await?;
    hub.until_it_is(id, "unavailable").await?;
    assert_eq!(log.lines(), [""; 0]);
    hub.stop().await
}

/// Only what was wanted of it is named, in one line.
#[tokio::test]
async fn an_output_that_was_told_nothing_is_not_named() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let dark = Device {
        obeys: false,
        output_names: ["Table", "Sofa", "Shelf"].map(str::to_owned).to_vec(),
        outputs: vec![false; 3],
        ..wall_switch()
    };
    let mut switch = dark.plug_in(&hub).await?;
    hub.until_it_is("switch.shelf", "off").await?;
    switch.is_asked("Status", "11").await?;
    switch.is_asked("Status", "5").await?;
    switch.says("stat/wall/POWER2", "ON")?;
    hub.until_it_is("switch.sofa", "on").await?;
    for id in ["switch.table", "switch.shelf"] {
        hub.call("switch.turn_on", id, json!({})).await?;
        switch.command().await?;
    }
    switch.unplug().await?;
    let line = log.line(1).await?;
    let named = "the connection to `switch.table` (Table), `switch.shelf` (Shelf) was lost";
    assert!(line.starts_with(named), "{line}");
    hub.stop().await
}

#[tokio::test]
async fn a_topic_that_no_device_can_have_for_itself_is_named_once() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let group = Device {
        topic: "tasmotas".to_owned(),
        ..lamp()
    };
    let group = group.plug_in(&hub).await?;
    assert_eq!(
        log.line(1).await?,
        "a device has the topic `tasmotas`, which no device can have for itself, so your home \
         cannot show it; give the device a topic of its own"
    );
    let group = group.unplug().await?;
    let _group = group.plug_in(&hub).await?;
    let _other = Device {
        topic: "other".to_owned(),
        ..other_lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    assert_eq!(hub.ids(), ["switch.reading_lamp"]);
    log.line(1).await?;
    hub.stop().await
}

/// A topic can have nearly anything in it. The log stays one line for each
/// sentence, and short.
#[tokio::test]
async fn a_strange_topic_does_not_spoil_the_log() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let topic = format!("lamp\n\u{1b}[31m{}", "x".repeat(300));
    let status = json!({ "StatusNET": { "Mac": "none" } }).to_string();
    let _strange = Device {
        topic,
        address: "none".to_owned(),
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    let line = log.line(1).await?;
    assert!(
        line.starts_with("the device with the topic `lamp [31mxxx"),
        "{line}"
    );
    assert!(!line.contains(['\n', '\u{1b}']), "{line}");
    assert!(line.chars().count() < 250, "{line}");
    assert!(!line.contains(&status), "{line}");
    hub.stop().await
}

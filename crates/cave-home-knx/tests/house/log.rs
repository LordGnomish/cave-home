// SPDX-License-Identifier: Apache-2.0
//! What only the log can say: one sentence each time it begins, in words a
//! household understands.

use crate::hub::{Hub, config};
use crate::interface::Interface;
use crate::support::{TestError, TestResult, within};
use cave_home_knx::Payload;
use cave_home_knx::knxip::{Status, Transport};
use serde_json::json;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Level, Metadata, Subscriber};

/// What the adapter writes into the log.
#[derive(Clone, Default)]
struct Log {
    lines: Arc<Mutex<Vec<String>>>,
    /// Those of them that a home shows when nobody has asked for more.
    warnings: Arc<Mutex<Vec<String>>>,
    news: Arc<Notify>,
}

impl Log {
    /// The log of this thread, for as long as the guard lives. A test has one
    /// thread, and the adapter runs on it.
    fn new() -> (Self, DefaultGuard) {
        let log = Self::default();
        let guard = set_default(log.clone());
        (log, guard)
    }

    fn warnings(&self) -> Vec<String> {
        let warnings = self.warnings.lock().unwrap_or_else(PoisonError::into_inner);
        warnings.clone()
    }

    fn lines(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.clone()
    }

    /// Wait until there is a line with `text` in it.
    async fn line(&self, text: &str) -> Result<String, TestError> {
        within(&format!("`{text}` in the log"), async {
            loop {
                let found = self.lines().into_iter().find(|line| line.contains(text));
                if let Some(line) = found {
                    return line;
                }
                self.news.notified().await;
            }
        })
        .await
        .map_err(|error| format!("{error}: {:?}", self.lines()).into())
    }

    /// Wait until there are `count` lines with `text` in them.
    async fn lines_with(&self, text: &str, count: usize) -> TestResult {
        within(&format!("`{text}` {count} times in the log"), async {
            while self.count(text) < count {
                self.news.notified().await;
            }
        })
        .await
    }

    fn count(&self, text: &str) -> usize {
        let lines = self.lines();
        lines.iter().filter(|line| line.contains(text)).count()
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("cave_home_knx") && *metadata.level() <= Level::INFO
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut sentence = Sentence::default();
        event.record(&mut sentence);
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push(sentence.0.clone());
        drop(lines);
        if *event.metadata().level() <= Level::WARN {
            let mut warnings = self.warnings.lock().unwrap_or_else(PoisonError::into_inner);
            warnings.push(sentence.0);
        }
        self.news.notify_one();
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// The text of a line.
#[derive(Default)]
struct Sentence(String);

impl Visit for Sentence {
    fn record_debug(&mut self, _field: &Field, value: &dyn fmt::Debug) {
        self.0 = format!("{value:?}");
    }
}

#[tokio::test]
async fn a_connection_that_does_not_work_is_told_once() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.refuses = Some(Status::NoMoreConnections));
    let text = "switch: {name: A, address: 1/1/1, state_address: 1/2/1}";
    let hub = Hub::start_with(config(interface.way(), text)?)?;
    interface.asked(4).await?;
    let place = format!("the KNX interface at {}", interface.address.ip());
    let full = format!(
        "there is no connection to {place}: all its connections are in use; end another program \
         that uses it, or have one more connection set up in it"
    );
    assert_eq!(log.lines(), [full]);
    interface.behaves(|conduct| {
        conduct.refuses = None;
        conduct.wants_key = true;
    });
    log.line("those who have a key (KNX Secure)").await?;
    interface.behaves(|conduct| conduct.wants_key = false);
    let up = log.line("connected to").await?;
    assert_eq!(up, format!("connected to {place}"));
    interface.hangs_up();
    log.line("it has ended the connection").await?;
    interface.opened(2).await?;
    hub.stop().await
}

/// A home shows warnings and errors. That the connection is there for the first
/// time is neither, and that it is there again belongs to the one before.
#[tokio::test]
async fn a_connection_that_is_back_is_told_where_its_loss_was() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "switch: {name: A, address: 1/1/1, state_address: 1/2/1}";
    let hub = Hub::start(&interface, text).await?;
    log.line("connected to").await?;
    let is_about_the_line = |line: &String| line.contains("connect");
    let told = || -> Vec<String> {
        let warnings = log.warnings().into_iter();
        warnings.filter(is_about_the_line).collect()
    };
    assert_eq!(told(), [""; 0]);
    interface.hangs_up();
    log.lines_with("connected to", 2).await?;
    let told = told();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].contains("it has ended the connection"), "{told:?}");
    assert_eq!(told[1], "connected to the KNX interface at 127.0.0.1");
    hub.stop().await
}

#[tokio::test]
async fn an_address_nobody_answers_for_is_told_once() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "\nswitch:\n  - {name: Garden, address: 1/1/1, state_address: 1/2/1}\n";
    let hub = Hub::start(&interface, text).await?;
    let line = log.line("nothing in the house").await?;
    assert_eq!(
        line,
        "nothing in the house tells the state of \"Garden\" (address 1/2/1, line 3 of the file)"
    );
    // It is asked again after each command, and nothing is said about it.
    for _ in 0..2 {
        interface.questions();
        hub.call("switch.turn_on", "switch.garden", json!({}))
            .await?;
        interface.question("1/2/1").await?;
    }
    // After it has answered once it is worth a sentence again.
    interface.says("1/2/1", Payload::Small(1))?;
    hub.until_it_is("switch.garden", "on").await?;
    assert_eq!(log.count("nothing in the house"), 1);
    hub.call("switch.turn_off", "switch.garden", json!({}))
        .await?;
    log.lines_with("nothing in the house", 2).await?;
    hub.stop().await
}

/// Whoever has the text from another file says where in it a thing stands.
#[tokio::test]
async fn a_thing_is_named_with_its_place() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "\nswitch:\n  - {name: Garden, address: 1/1/1, state_address: 1/2/1}\n";
    let mut config = config(interface.way(), text)?;
    config
        .installation
        .is_from(|line| format!("house.yaml, line {}", line + 10));
    let hub = Hub::start_with(config)?;
    assert_eq!(
        log.line("nothing in the house").await?,
        "nothing in the house tells the state of \"Garden\" (address 1/2/1, house.yaml, line 13)"
    );
    hub.stop().await
}

/// Not even the interface gets rid of the questions. Each one makes room for
/// the next all the same.
#[tokio::test]
async fn a_cable_nobody_is_on_is_told_for_each_address() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.nobody_takes_it = true);
    let text = "
sensor:
  - {name: One, state_address: 6/0/1, type: temperature}
  - {name: Two, state_address: 6/0/2, type: temperature}
  - {name: Three, state_address: 6/0/3, type: temperature}
";
    let hub = Hub::start(&interface, text).await?;
    for name in ["One", "Two", "Three"] {
        log.line(&format!("the state of \"{name}\"")).await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn a_value_of_another_type_is_told_once() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "sensor: {name: Roof, state_address: 6/0/1, type: temperature}";
    let hub = Hub::start(&interface, text).await?;
    for value in [1, 2, 3] {
        interface.says("6/0/1", Payload::Bytes(vec![value]))?;
    }
    interface.says("6/0/1", Payload::Bytes(vec![0x0c, 0x1a]))?;
    hub.until_it_is("sensor.roof", "21.0").await?;
    assert_eq!(log.count("Roof"), 1, "{:?}", log.lines());
    let line = log.line("Roof").await?;
    assert_eq!(
        line,
        "what is told about \"Roof\" (address 6/0/1, line 1 of the file) is of another kind than \
         the file says"
    );
    hub.stop().await
}

/// One bit is no number of a scene, and calls none.
#[tokio::test]
async fn a_scene_that_is_called_with_something_else_is_told() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "scene: {name: Film, address: 8/0/1, scene_number: 2}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("8/0/1", Payload::Small(1))?;
    assert_eq!(
        log.line("Film").await?,
        "what is told about \"Film\" (address 8/0/1, line 1 of the file) is of another kind than \
         the file says"
    );
    assert_eq!(hub.state("scene.film").as_deref(), Some("unknown"));
    hub.stop().await
}

/// Groups that are not in the file are nobody's business.
#[tokio::test]
async fn a_telegram_that_wants_a_key_is_told_once() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "sensor: {name: Roof, state_address: 6/0/1, type: temperature}";
    let hub = Hub::start(&interface, text).await?;
    for address in ["6/0/2", "6/0/1", "6/0/1"] {
        interface.says_secured(address)?;
    }
    interface.says("6/0/1", Payload::Bytes(vec![0x0c, 0x1a]))?;
    hub.until_it_is("sensor.roof", "21.0").await?;
    assert_eq!(log.count("KNX Secure"), 1, "{:?}", log.lines());
    assert_eq!(
        log.line("KNX Secure").await?,
        "what is said at the address 6/0/1 is only for those who have a key (KNX Secure), which \
         cave-home cannot do yet"
    );
    hub.stop().await
}

#[tokio::test]
async fn what_the_file_has_and_the_home_has_not_is_told() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "
binary_sensor:
  - {name: Button, state_address: 1/1/1, context_timeout: 1}
fan:
  - {name: Bath, address: 1/1/3}
";
    let hub = Hub::start(&interface, text).await?;
    let lines = log.lines();
    assert_eq!(
        lines[..2],
        [
            "KNX file, line 3, binary sensor \"Button\": `context_timeout` is not possible yet; the \
             binary sensor works without it",
            "KNX file, line 4: `fan` is not possible yet; nothing of it is in the home",
        ]
    );
    hub.stop().await
}

/// Nobody could stop it: whoever looks at the home and at the log knows.
#[tokio::test]
async fn a_blind_that_cannot_be_stopped_is_told() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover: {name: Shutter, move_long_address: 3/0/1, stop_address: 3/1/1, \
                travelling_time_down: 0.2, travelling_time_up: 0.2}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("3/0/1", Payload::Small(1))?;
    hub.until_it_is("cover.shutter", "closed").await?;
    interface.behaves(|conduct| {
        conduct.refuses_group.insert("3/1/1".to_owned(), 9);
    });
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    assert_eq!(
        log.line("Shutter").await?,
        "nothing has taken the stop for \"Shutter\" (address 3/1/1, line 1 of the file) — it \
         goes on to its end"
    );
    hub.until_it_has("cover.shutter", "current_position", json!(100))
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_without_a_value_is_told_once() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "sensor: {name: Roof, state_address: 6/0/1, type: temperature}";
    let hub = Hub::start(&interface, text).await?;
    for value in [[0x0c, 0x1a], [0x7f, 0xff], [0x7f, 0xff]] {
        interface.says("6/0/1", Payload::Bytes(value.to_vec()))?;
    }
    assert_eq!(
        log.line("Roof").await?,
        "the device behind \"Roof\" (address 6/0/1, line 1 of the file) says that it has no \
         value at the moment"
    );
    hub.until_it_is("sensor.roof", "unknown").await?;
    // Something else is wrong with this one.
    interface.says("6/0/1", Payload::Bytes(vec![1]))?;
    interface.says("6/0/1", Payload::Bytes(vec![0x0c, 0x1a]))?;
    hub.until_it_is("sensor.roof", "21.0").await?;
    assert_eq!(log.count("no value"), 1, "{:?}", log.lines());
    assert_eq!(log.count("of another kind"), 1, "{:?}", log.lines());
    hub.stop().await
}

/// The connection is gone until the shutter is at its end.
#[tokio::test]
async fn a_blind_that_nobody_could_stop_is_told() -> TestResult {
    let (log, _guard) = Log::new();
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover: {name: Shutter, move_long_address: 3/0/1, stop_address: 3/1/1, \
                travelling_time_down: 0.2, travelling_time_up: 0.6}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("3/0/1", Payload::Small(1))?;
    hub.until_it_is("cover.shutter", "closed").await?;
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    interface.behaves(|conduct| conduct.refuses = Some(Status::NoMoreConnections));
    interface.hangs_up();
    hub.until_it_is("cover.shutter", "unavailable").await?;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    interface.behaves(|conduct| conduct.refuses = None);
    hub.until_it_has("cover.shutter", "current_position", json!(100))
        .await?;
    assert_eq!(
        log.line("Shutter").await?,
        "nobody could stop \"Shutter\" (address 3/1/1, line 1 of the file) without a connection \
         — it has gone on to its end"
    );
    hub.stop().await
}

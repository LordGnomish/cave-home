// SPDX-License-Identifier: Apache-2.0
//! What only the log can say: one sentence each time it begins.

use crate::modern::{Fault, Modern};
use crate::relays::boiler;
use crate::support::{Hub, TestError, TestResult, impatient, settings, within};
use cave_home_shelly::{Password, ShellyConfig, ShellyDevice};
use parking_lot::Mutex;
use serde_json::json;
use std::fmt;
use std::sync::Arc;
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Metadata, Subscriber};

/// What the adapter writes into the log.
#[derive(Clone, Default)]
struct Log {
    lines: Arc<Mutex<Vec<String>>>,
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

    /// Wait until there are `count` lines, and return the last one.
    async fn line(&self, count: usize) -> Result<String, TestError> {
        within("a line in the log", async {
            while self.lines.lock().len() < count {
                self.news.notified().await;
            }
        })
        .await?;
        let lines = self.lines.lock().clone();
        assert_eq!(lines.len(), count, "{lines:?}");
        lines.last().cloned().ok_or_else(|| "no line".into())
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "cave_home_shelly"
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut sentence = Sentence::default();
        event.record(&mut sentence);
        self.lines.lock().push(sentence.0);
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

/// A home that does not wait long for `device`.
fn hub(device: ShellyDevice) -> Result<Hub, TestError> {
    Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![device])?
    })
}

#[tokio::test]
async fn a_device_without_power_is_named_each_time_it_begins() -> TestResult {
    let (log, _listening) = Log::new();
    let mut boiler = Modern::plug_in(boiler()).await?;
    let place = boiler.address.to_string();
    let hub = hub(boiler.told()?)?;
    hub.until_it_is("switch.boiler", "off").await?;
    for time in 0..2 {
        boiler.unplug().await;
        let line = log.line(2 * time + 1).await?;
        assert_eq!(
            line,
            format!(
                "the Shelly device `Boiler` at {place} is not in your home: It does not answer. \
                 Check that it has power, and that this is still its address."
            )
        );
        // It is asked again and again, and nothing more is said.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        boiler.plug_in_again().await?;
        let line = log.line(2 * time + 2).await?;
        assert_eq!(line, format!("the Shelly device at {place} is there now"));
        hub.until_it_is("switch.boiler", "off").await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn an_address_with_something_else_is_named() -> TestResult {
    let (log, _listening) = Log::new();
    let printer = Modern::plug_in(boiler()).await?;
    let page = Fault::Raw("<html>printer</html>".to_owned());
    printer.with(|model| model.answers.insert("GET /shelly".to_owned(), page));
    let hub = hub(printer.told()?)?;
    let line = log.line(1).await?;
    assert!(
        line.ends_with("is not a Shelly device. Check the address."),
        "{line}"
    );
    // What it has said is not for the log.
    assert!(!line.contains("printer"), "{line}");
    let asked = printer.asked_for("GET /shelly").len();
    printer.is_asked("GET /shelly", asked + 3).await?;
    log.line(1).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_password_is_not_in_the_log() -> TestResult {
    let (log, _listening) = Log::new();
    let boiler = Modern::plug_in(boiler().locked("open sesame")).await?;
    let hub = hub(ShellyDevice {
        password: Some(Password::new("open barley")),
        ..boiler.told()?
    })?;
    let line = log.line(1).await?;
    assert!(line.contains("Its password is another one"), "{line}");
    assert!(!line.contains("open"), "{line}");
    hub.stop().await
}

#[tokio::test]
async fn a_door_that_is_taken_is_named_and_the_rest_works() -> TestResult {
    let (log, _listening) = Log::new();
    let boiler = Modern::plug_in(boiler()).await?;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0")?;
    let udp = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let mut config = settings(vec![boiler.told()?])?;
    config.visitors = Some(tcp.local_addr()?);
    if let Some(changes) = &mut config.changes {
        changes.listen = udp.local_addr()?;
    }
    let hub = Hub::set_up(config)?;
    log.line(2).await?;
    let lines = log.lines.lock().clone();
    assert!(
        lines[0].starts_with("older Shelly devices are asked for their state"),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with("battery sensors by Shelly do not find your home"),
        "{lines:?}"
    );
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn only_a_file_that_is_damaged_is_named() -> TestResult {
    let (log, _listening) = Log::new();
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = || -> Result<ShellyConfig, TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            ..settings(Vec::new())?
        })
    };
    // The first start of all.
    hub.look_after(config()?)?;
    hub.stop_adapter().await?;
    hub.look_after(config()?)?;
    hub.stop_adapter().await?;
    assert_eq!(*log.lines.lock(), Vec::<String>::new());
    for text in ["{", r#"{"version": 99, "devices": {}}"#] {
        let before = log.lines.lock().len();
        std::fs::write(&memory, text)?;
        hub.look_after(config()?)?;
        let line = log.line(before + 1).await?;
        assert!(
            line.starts_with("the last words of your battery sensors in"),
            "{line}"
        );
        hub.stop_adapter().await?;
    }
    // Below a file, nothing can be read or written.
    let before = log.lines.lock().len();
    hub.look_after(ShellyConfig {
        memory: Some(memory.join("shelly.json")),
        ..settings(Vec::new())?
    })?;
    log.line(before + 1).await?;
    hub.stop_adapter().await?;
    let line = log.line(before + 2).await?;
    assert!(line.contains("could not be saved in"), "{line}");
    hub.stop().await
}

#[tokio::test]
async fn a_guest_whose_time_is_over_at_the_start_is_named() -> TestResult {
    let (log, _listening) = Log::new();
    let bath = Modern::plug_in(crate::sleepers::bath()).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = || -> Result<ShellyConfig, TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            ..settings(Vec::new())?
        })
    };
    hub.look_after(config()?)?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    hub.stop_adapter().await?;
    let mut kept: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&memory)?)?;
    kept["devices"]["00005E005371"]["heard"] = json!(1);
    std::fs::write(&memory, kept.to_string())?;
    hub.look_after(config()?)?;
    // A rule may go by it.
    let line = log.line(1).await?;
    assert!(
        line.starts_with("the Shelly device `Bath` is not in your home: It does not answer."),
        "{line}"
    );
    hub.stop().await
}

#[tokio::test]
async fn a_guest_that_is_too_old_is_named_once() -> TestResult {
    let (log, _listening) = Log::new();
    let hub = Hub::with(Vec::new())?;
    let mut model = crate::sleepers::bath();
    model.info["ver"] = json!("0.14.1");
    let bath = Modern::plug_in(model).await?;
    for _ in 0..5 {
        let answer = bath
            .wakes_up(hub.visitors()?, std::future::pending::<TestResult>())
            .await;
        assert!(answer.is_err(), "the hub hangs up");
    }
    let line = log.line(1).await?;
    assert!(
        line.starts_with("the Shelly device `00005E005371` is not in your home"),
        "{line}"
    );
    assert!(line.contains("software is too old"), "{line}");
    // It has new software, and is there.
    bath.with(|model| model.info["ver"] = json!("1.4.4"));
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    hub.stop().await
}

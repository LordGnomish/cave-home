// SPDX-License-Identifier: Apache-2.0
//! What only the log can say: one sentence each time it begins.

use crate::strip::{Says, Strip, television};
use crate::support::{Hub, TestError, TestResult, quick, within};
use cave_home_lighting_wled::home::{Pace, Wled, WledConfig};
use parking_lot::Mutex;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Metadata, Subscriber};

/// What the adapter writes into the log, and the home about a call.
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
        ["cave_home_lighting_wled", "cave_home_hub"].contains(&metadata.target())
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

#[tokio::test]
async fn a_strip_without_power_is_named_each_time_it_begins() -> TestResult {
    let (log, _listening) = Log::new();
    let mut strip = Strip::plug_in(television()).await?;
    let place = strip.address.to_string();
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    for time in 0..2 {
        strip.unplug().await;
        let line = log.line(2 * time + 1).await?;
        assert_eq!(
            line,
            format!(
                "the light strip at {place} does not answer — check that it has power, and that \
                 this is still its address"
            )
        );
        // It is asked again and again, and nothing more is said.
        tokio::time::sleep(Duration::from_millis(100)).await;
        strip.plug_in_again().await?;
        let line = log.line(2 * time + 2).await?;
        assert_eq!(line, format!("the light strip at {place} is there now"));
        hub.until_it_is("light.television", "on").await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn an_address_with_something_else_is_named() -> TestResult {
    let (log, _listening) = Log::new();
    let strip = Strip::plug_in(television()).await?;
    strip.says(
        "/json/si",
        Says::Text(200, "<html>printer</html>".to_owned()),
    );
    let hub = Hub::with(&[&strip])?;
    let line = log.line(1).await?;
    assert!(line.starts_with("what answers at 127.0.0.1:"), "{line}");
    assert!(line.ends_with("check the address"), "{line}");
    // What it has said is not for the log.
    assert!(!line.contains("printer"), "{line}");
    let asked = strip.times("GET /json/si");
    strip.is_asked("GET /json/si", asked + 3).await?;
    log.line(1).await?;
    hub.stop().await
}

/// It is there, and it is a light strip. Nobody has to look for another address.
#[tokio::test]
async fn a_strip_that_never_has_time_is_named_as_one() -> TestResult {
    let (log, _listening) = Log::new();
    let strip = Strip::plug_in(television()).await?;
    strip.says("/json/si", Says::Text(503, r#"{"error":3}"#.to_owned()));
    let hub = Hub::with(&[&strip])?;
    let line = log.line(1).await?;
    assert_eq!(
        line,
        format!(
            "the light strip at {} is too busy to answer — if that does not end by itself, take \
             its power for a moment",
            strip.address
        )
    );
    strip.is_well();
    let line = log.line(2).await?;
    assert!(line.ends_with("is there now"), "{line}");
    hub.stop().await
}

/// Whoever reads the log looks for the address in the file they have written, and
/// what they have there as a secret can be found in a line and taken out of it.
#[tokio::test]
async fn a_strip_is_named_by_its_address_as_it_is_written() -> TestResult {
    let (log, _listening) = Log::new();
    let strip = Strip::plug_in(television()).await?;
    strip.says("/json/si", Says::Text(503, String::new()));
    let mut hub = Hub::empty()?;
    let written = format!("http://{}/", strip.address);
    let config = WledConfig {
        devices: vec![written.parse()?],
        pace: quick(),
        ..WledConfig::default()
    };
    hub.adapter = Some(Wled::start(config, &hub.home)?);
    let named = format!("the light strip at {written} ");
    let line = log.line(1).await?;
    assert!(line.starts_with(&named), "{line}");
    strip.is_well();
    assert_eq!(log.line(2).await?, format!("{named}is there now"));
    hub.until_it_is("light.television", "on").await?;
    strip.line(1).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_strip_with_two_addresses_is_named_once() -> TestResult {
    let (log, _listening) = Log::new();
    let one = Strip::plug_in(television()).await?;
    let other = Strip::plug_in(television()).await?;
    // One that is written twice is one address. It is asked once: then it tells
    // of changes by itself.
    let pace = Pace {
        poll: Duration::from_secs(3600),
        ..quick()
    };
    let hub = Hub::at_pace(&[&one, &one], pace)?;
    hub.until_it_is("light.television", "on").await?;
    one.line(1).await?;
    assert_eq!(one.times("GET /json/si"), 1);
    assert!(log.lines.lock().is_empty());
    hub.stop().await?;
    let hub = Hub::with(&[&one, &other])?;
    let line = log.line(1).await?;
    assert!(
        line.contains("is in your home by another address already"),
        "{line}"
    );
    one.is_asked("GET /json/si", 2).await?;
    other.is_asked("GET /json/si", 1).await?;
    let second = if line.contains(&one.address.to_string()) {
        &one
    } else {
        &other
    };
    let asked = second.times("GET /json/si");
    second.is_asked("GET /json/si", asked + 3).await?;
    log.line(1).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_call_for_something_that_is_not_there_is_named() -> TestResult {
    let (log, _listening) = Log::new();
    let hub = Hub::with(&[])?;
    let faster = serde_json::json!({ "speed": 200 });
    hub.call("wled.effect", "light.attic", faster).await?;
    let line = log.line(1).await?;
    assert_eq!(
        line,
        "wled.effect: your home cannot reach light.attic — check how it is written, and that it has power"
    );
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! What a person has to know and only the log can say: one sentence each time it
//! begins, with what to do about it, and never the access code of a bridge.

use crate::bridge::{Bridge, FRONT, TOKEN, front_door};
use crate::lock::{Lock, but, front_door as says};
use crate::support::{FRONT_DOOR, Hub, Scratch, TestError, TestResult, pace, within};
use cave_home_lock::home::{MAX_DEVICES, NukiConfig, Pace};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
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

    /// Wait until there are `count` lines, and return the last one.
    async fn line(&self, count: usize) -> Result<String, TestError> {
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
        metadata.target().starts_with("cave_home_lock")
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

#[tokio::test]
async fn a_wrong_access_code_is_said_once_and_not_tried_all_the_time() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let refused = Duration::from_millis(200);
    let hub = Hub::with(&scratch, bridge.at(Pace { refused, ..pace() })).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    // Somebody sets another one in the app.
    bridge.state().token = "another-one";
    let line = log.line(1).await?;
    assert_eq!(
        line,
        "the bridge of your locks at `127.0.0.1` does not accept the access code your home has \
         for it — copy the code from the Nuki app once more, and check that the clock of this \
         computer is right"
    );
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    let started = tokio::time::Instant::now();
    bridge.is_asked("list", 2).await?;
    assert!(started.elapsed() >= refused, "it is not asked every moment");
    bridge.state().token = TOKEN;
    assert_eq!(
        log.line(2).await?,
        "the bridge of your locks at `127.0.0.1` works again"
    );
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    for line in log.lines() {
        assert!(!line.contains(TOKEN) && !line.contains("hash"), "{line}");
    }
    hub.stop().await
}

#[tokio::test]
async fn what_is_wrong_with_a_bridge_is_said_in_plain_words() -> TestResult {
    for (status, sentence) in [
        (
            Some(403),
            "does not let your home in — switch that on in the Nuki app",
        ),
        (
            Some(500),
            "what answers at `127.0.0.1` is no bridge of Nuki",
        ),
        (Some(503), "does not answer — check that it has power"),
    ] {
        let (log, _listening) = Log::new();
        let scratch = Scratch::new()?;
        let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
        bridge.state().status = status;
        let hub = Hub::with(&scratch, bridge.config()).await?;
        let line = log.line(1).await?;
        assert!(line.contains(sentence), "{status:?}: {line}");
        // One that lets nobody in is not asked again that soon.
        if status != Some(403) {
            bridge.is_asked("list", 2).await?;
        }
        assert_eq!(log.lines().len(), 1);
        hub.stop().await?;
    }
    Ok(())
}

/// Somebody else asks it something in the moment in which the hub starts.
#[tokio::test]
async fn a_bridge_that_is_busy_for_a_moment_is_none_that_does_not_answer() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    bridge.state().status = Some(503);
    let trust = Duration::from_secs(30);
    let hub = Hub::with(&scratch, bridge.at(Pace { trust, ..pace() })).await?;
    bridge.is_asked("list", 2).await?;
    bridge.state().status = None;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    assert!(log.lines().is_empty(), "{:?}", log.lines());
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_outside_of_the_home_is_not_asked() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[]).await?;
    let mut config = bridge.config();
    config.bridges[0].host = "192.0.2.10".to_owned();
    let hub = Hub::with(&scratch, config).await?;
    let line = log.line(1).await?;
    assert_eq!(
        line,
        "the bridge of your locks at `192.0.2.10` is not in the network of your home, so your \
         home does not talk to it"
    );
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_that_calls_three_others_says_why_changes_come_late() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let others = (0..3).map(|id| (id, format!("http://192.0.2.7:8000/{id}")));
    bridge.state().calls = others.collect();
    let calls = Duration::from_millis(50);
    let config = NukiConfig {
        listen: Some("127.0.0.1:0".parse()?),
        ..bridge.at(Pace { calls, ..pace() })
    };
    let hub = Hub::with(&scratch, config).await?;
    let line = log.line(1).await?;
    assert!(line.contains("it can do that for three programs"), "{line}");
    bridge.is_asked("callback/add", 2).await?;
    assert_eq!(log.lines().len(), 1);
    assert_eq!(bridge.state().calls.len(), 3);
    hub.stop().await
}

#[tokio::test]
async fn a_place_that_cannot_be_used_is_no_reason_not_to_start() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let config = NukiConfig {
        // The bridge of the test has it.
        listen: Some(bridge.address),
        ..bridge.config()
    };
    let hub = Hub::with(&scratch, config).await?;
    let line = log.line(1).await?;
    assert!(line.contains("changes show up a little later"), "{line}");
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    assert_eq!(bridge.asked("callback/add").len(), 0);
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_nobody_knows_is_named() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let _lock = Lock::connect(&hub, &but(says(), &[("deviceType", "9")])).await?;
    let line = log.line(1).await?;
    assert!(
        line.contains("the lock with the number 2B00F1C4 does not say what it is"),
        "{line}"
    );
    assert_eq!(hub.shown(), []);
    hub.stop().await
}

#[tokio::test]
async fn a_home_that_is_full_says_so_once() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let locks = (1..=MAX_DEVICES as u64 + 2).map(|id| (id, front_door()));
    let bridge = Bridge::start(&locks.collect::<Vec<_>>()).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    let line = log.line(1).await?;
    assert_eq!(
        line,
        "your home has room for 32 locks, and all of it is taken; `Front door` and any further \
         one are left out"
    );
    bridge.is_asked("list", 2).await?;
    assert_eq!(hub.home.devices().list().len(), MAX_DEVICES);
    hub.says("nuki/2B00F1C4/connected", "true", false).await?;
    hub.says("nuki/2B00F1C4/deviceType", "4", false).await?;
    bridge.is_asked("list", 2).await?;
    assert_eq!(log.lines().len(), 1);
    hub.stop().await
}

/// Two hubs, or one that has started again at once, can sign a question with the
/// same number in the same second. A bridge takes it for one it has heard.
#[tokio::test]
async fn a_question_that_sounds_like_an_earlier_one_is_asked_once_more() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    bridge.state().repeats = 1;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    bridge.state().repeats = 1;
    hub.call("lock.lock", FRONT_DOOR, serde_json::json!({}))
        .await?;
    assert!(log.lines().is_empty(), "{:?}", log.lines());
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! What only the log can say: one sentence each time it begins.

use crate::bridge::HOT_WATER;
use crate::support::{Hub, TestResult};
use crate::vitocal::{Vitocal, winter};
use std::cell::RefCell;
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, Once, PoisonError};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::set_global_default;
use tracing::{Event, Metadata, Subscriber};

/// What the adapter writes into the log.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

thread_local! {
    /// Where the lines of this thread go, while somebody wants them.
    static HERE: RefCell<Option<Log>> = const { RefCell::new(None) };
}

/// While it lives, the lines of this thread are kept.
pub struct Listening;

impl Drop for Listening {
    fn drop(&mut self) {
        HERE.with_borrow_mut(|here| *here = None);
    }
}

/// Have every line of every test go to the log of its own thread from now on. A log
/// that comes and goes with a test would miss a line now and then that another
/// test was the first to write.
pub fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Nobody else in here sets one.
        let _ = set_global_default(Everybody);
    });
}

impl Log {
    /// The log of this thread, for as long as the guard lives. A test has one
    /// thread, and the adapter runs on it.
    pub fn new() -> (Self, Listening) {
        listen();
        let log = Self::default();
        HERE.with_borrow_mut(|here| *here = Some(log.clone()));
        (log, Listening)
    }

    pub fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keep `line` in the log of this thread, if it has one.
    fn keep(line: String) {
        // At the end of a thread there may be none any more.
        let _ = HERE.try_with(|here| {
            if let Some(log) = here.borrow().as_ref() {
                let mut lines = log.0.lock().unwrap_or_else(PoisonError::into_inner);
                lines.push(line);
            }
        });
    }
}

/// The one that hears all threads.
struct Everybody;

impl Subscriber for Everybody {
    /// Everything, also what a library says for those who look for a mistake.
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let mut text = Sentence::default();
        span.record(&mut text);
        Log::keep(text.0);
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut text = Sentence(format!("{}: ", event.metadata().target()));
        event.record(&mut text);
        Log::keep(text.0);
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// The text of a line.
#[derive(Default)]
struct Sentence(String);

impl Visit for Sentence {
    fn record_debug(&mut self, _field: &Field, value: &dyn fmt::Debug) {
        let _ = write!(self.0, "{value:?}");
    }
}

/// The lines of the adapter itself.
pub fn own(log: &Log) -> Vec<String> {
    let lines = log.lines().into_iter();
    lines
        .filter(|line| line.starts_with("cave_home_hvac"))
        .collect()
}

#[tokio::test]
async fn a_heat_pump_that_is_gone_is_said_once_each_time() -> TestResult {
    let (log, _guard) = Log::new();
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    assert_eq!(own(&log), Vec::<String>::new());
    let model = pump.goes().await?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    hub.says("open3e/LWT", "offline").await?;
    let pump = Vitocal::connect(hub.address, model).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("Heat pump does not say anything"),
        "{lines:?}"
    );
    pump.goes().await?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    assert_eq!(own(&log).len(), 2);
    hub.stop().await
}

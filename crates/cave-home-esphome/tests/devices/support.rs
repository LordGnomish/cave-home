// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home in a folder of its own, the adapter, and the
//! log.

use crate::node::Node;
use cave_home_esphome::adapter::{DeviceConfig, Esphome, Key};
use cave_home_hub::{Event, Home, HomeConfig, ListenerHandle};
use serde_json::{Value, json};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default, set_global_default};
use tracing::{Level, Metadata, Subscriber};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// The pause of somebody who looks again and again.
pub async fn a_moment() {
    tokio::time::sleep(Duration::from_millis(2)).await;
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        everybody_listens();
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-esphome-test-{}-{number}", std::process::id());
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

/// Where `node` is reached.
pub fn at(node: &Node) -> DeviceConfig {
    let mut config = DeviceConfig::new(node.address.ip().to_string());
    config.port = node.address.port();
    config.locks = Some(true);
    config
}

/// The same with a key.
pub fn with_key(node: &Node, key: [u8; 32]) -> DeviceConfig {
    let mut config = at(node);
    config.key = Some(Key::from(key));
    config
}

/// A running home with the adapter.
pub struct Hub {
    pub home: Home,
    pub adapter: Option<Esphome>,
}

impl Hub {
    pub fn start(scratch: &Scratch, devices: Vec<DeviceConfig>) -> Result<Self, TestError> {
        let home = Home::start(HomeConfig {
            data_dir: scratch.0.clone(),
        })?;
        let adapter = Esphome::start(devices, home.clone())?;
        Ok(Self {
            home,
            adapter: Some(adapter),
        })
    }

    /// The same, with an adapter that remembers its devices.
    pub fn start_again(scratch: &Scratch, devices: Vec<DeviceConfig>) -> Result<Self, TestError> {
        let home = Home::start(HomeConfig {
            data_dir: scratch.0.clone(),
        })?;
        let adapter = Esphome::start_in(&scratch.0, devices, home.clone())?;
        Ok(Self {
            home,
            adapter: Some(adapter),
        })
    }

    pub async fn stop_adapter(&mut self) -> TestResult {
        let adapter = self.adapter.take().ok_or("there is no adapter")?;
        within("the stop of the adapter", adapter.stop()).await
    }

    /// Stop everything in the order in which the program does.
    pub async fn stop(mut self) -> TestResult {
        if self.adapter.is_some() {
            self.stop_adapter().await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        Ok(())
    }

    /// The state of `entity_id`, if the home knows it.
    pub fn state(&self, entity_id: &str) -> Option<String> {
        Some(self.home.states().get(entity_id)?.state)
    }

    /// The attributes of `entity_id`, without the name.
    pub fn attributes(&self, entity_id: &str) -> Value {
        let state = self.home.states().get(entity_id);
        json!(state.map(|state| {
            let mut attributes = state.attributes;
            attributes.remove("friendly_name");
            attributes
        }))
    }

    /// The ids of all entities the home knows.
    pub fn ids(&self) -> Vec<String> {
        let entities = self.home.entities().list();
        entities
            .into_iter()
            .map(|entity| entity.entity_id)
            .collect()
    }

    /// Wait until `is_so`.
    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn(&Self) -> bool + Send + Sync,
    ) -> TestResult {
        let news = Arc::new(Notify::new());
        let teller = news.clone();
        let _listening = self
            .home
            .bus()
            .async_listen_dyn("*", Arc::new(move |_: &Event| teller.notify_one()));
        let so = within(what, async {
            while !is_so(self) {
                news.notified().await;
            }
        });
        so.await.map_err(|error| {
            let states = self.home.states().all(None).into_iter();
            let shown: Vec<_> = states.map(|is| (is.entity_id, is.state)).collect();
            format!("{error}; the home has {shown:?}").into()
        })
    }

    /// Wait until `entity_id` is in `state`.
    pub async fn until_it_is(&self, entity_id: &str, state: &str) -> TestResult {
        let what = format!("{entity_id} is {state}");
        self.until(&what, |hub| hub.state(entity_id).as_deref() == Some(state))
            .await
    }

    /// Call a service of the home for `entity_id`, with more in `data`.
    pub async fn call(&self, service: &str, entity_id: &str, data: Value) -> TestResult {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        let mut data = data;
        data["entity_id"] = json!(entity_id);
        let services = self.home.services();
        let call = services.call(domain, service, Some(data), None, false);
        within("the call of a service", call).await??;
        Ok(())
    }

    /// The error of such a call.
    pub async fn refused(
        &self,
        service: &str,
        entity_id: &str,
        data: Value,
    ) -> Result<String, TestError> {
        match self.call(service, entity_id, data).await {
            Ok(()) => Err(format!("{service} is possible for {entity_id}").into()),
            Err(error) => Ok(error.to_string()),
        }
    }
}

/// The states an entity has, one after the other.
pub struct Changes {
    changes: UnboundedReceiver<(String, String)>,
    _listening: ListenerHandle,
}

impl Changes {
    /// Everything that changes in `home` from now on.
    pub fn of(home: &Home) -> Self {
        let (sender, changes) = unbounded_channel();
        let note = move |event: &Event| {
            let text = |value: &Value| value.as_str().unwrap_or("gone").to_owned();
            let id = text(&event.data["entity_id"]);
            let _ = sender.send((id, text(&event.data["new_state"]["state"])));
        };
        Self {
            changes,
            _listening: home.bus().async_listen_dyn("state_changed", Arc::new(note)),
        }
    }

    /// The states `entity_id` has had until now.
    pub fn so_far(&mut self, entity_id: &str) -> Vec<String> {
        let mut states: Vec<String> = Vec::new();
        while let Ok((id, state)) = self.changes.try_recv() {
            // Another attribute is a change as well.
            if id == entity_id && states.last() != Some(&state) {
                states.push(state);
            }
        }
        states
    }
}

/// Have somebody listen to the log on every thread, whoever comes first.
///
/// Whether anybody listens to a line is remembered for the whole process when
/// the line is reached for the first time. On a thread without a log that
/// would be no, also for the tests that look at it.
fn everybody_listens() {
    static ONCE: Once = Once::new();
    // It fails if there is one already, which is as good.
    ONCE.call_once(|| {
        let _ = set_global_default(Log::default());
    });
}

/// What the adapter writes into the log.
#[derive(Clone, Default)]
pub struct Log {
    lines: Arc<Mutex<Vec<String>>>,
    /// Those of them that a home shows when nobody has asked for more.
    warnings: Arc<Mutex<Vec<String>>>,
    news: Arc<Notify>,
}

impl Log {
    /// The log of this thread, for as long as the guard lives. A test has one
    /// thread, and the adapter runs on it.
    pub fn new() -> (Self, DefaultGuard) {
        everybody_listens();
        let log = Self::default();
        let guard = set_default(log.clone());
        (log, guard)
    }

    pub fn lines(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.clone()
    }

    pub fn warnings(&self) -> Vec<String> {
        let warnings = self.warnings.lock().unwrap_or_else(PoisonError::into_inner);
        warnings.clone()
    }

    /// Wait until there are `count` lines, and return the last one.
    pub async fn line(&self, count: usize) -> Result<String, TestError> {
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
        metadata.target().starts_with("cave_home_esphome")
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut sentence = Sentence::default();
        event.record(&mut sentence);
        if *event.metadata().level() <= Level::WARN {
            let mut warnings = self.warnings.lock().unwrap_or_else(PoisonError::into_inner);
            warnings.push(sentence.0.clone());
        }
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

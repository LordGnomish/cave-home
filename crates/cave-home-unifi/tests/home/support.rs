// SPDX-License-Identifier: Apache-2.0
//! What every test needs: time limits, folders, and a look at the home.

use cave_home_hub::{Event, Home, HomeConfig, ListenerHandle};
use serde_json::{Value, json};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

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

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-unifi-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The home that has its data in this folder.
    pub fn home(&self) -> Result<Home, TestError> {
        Ok(Home::start(HomeConfig {
            data_dir: self.path().to_owned(),
        })?)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The state of `entity_id`, if the home knows it.
pub fn state(home: &Home, entity_id: &str) -> Option<String> {
    Some(home.states().get(entity_id)?.state)
}

/// The attributes of `entity_id`.
pub fn shown(home: &Home, entity_id: &str) -> Value {
    json!(home.states().get(entity_id).map(|state| state.attributes))
}

/// The ids of all entities the home knows.
pub fn ids(home: &Home) -> Vec<String> {
    let entities = home.entities().list().into_iter();
    entities.map(|entity| entity.entity_id).collect()
}

/// Wait until `is_so`.
pub async fn until(home: &Home, what: &str, is_so: impl Fn() -> bool + Send + Sync) -> TestResult {
    let news = Arc::new(Notify::new());
    let teller = news.clone();
    let _listening = home
        .bus()
        .async_listen_dyn("*", Arc::new(move |_: &Event| teller.notify_one()));
    let waiting = async {
        while !is_so() {
            news.notified().await;
        }
    };
    let found = within(what, waiting).await;
    found.map_err(|error| {
        let states = home.states().all(None).into_iter();
        let states: Vec<_> = states.map(|state| (state.entity_id, state.state)).collect();
        format!("{error}; the home has {states:?}").into()
    })
}

/// Wait until `entity_id` is in `state`.
pub async fn until_it_is(home: &Home, entity_id: &str, wanted: &str) -> TestResult {
    let what = format!("{entity_id} is {wanted}");
    until(home, &what, || {
        state(home, entity_id).as_deref() == Some(wanted)
    })
    .await
}

/// Call a service of the home for `entity_id`, with more in `data`.
pub async fn call(home: &Home, service: &str, entity_id: &str, data: Value) -> TestResult {
    let (domain, service) = service.split_once('.').ok_or("no service")?;
    let mut data = data;
    data["entity_id"] = json!(entity_id);
    let call = home
        .services()
        .call(domain, service, Some(data), None, false);
    within("the call of a service", call).await??;
    Ok(())
}

/// What the home shows, as it changes: entity ids and states.
pub struct Changes {
    heard: UnboundedReceiver<(String, String)>,
    /// Those that nobody has asked for yet.
    others: Vec<(String, String)>,
    _listening: ListenerHandle,
}

impl Changes {
    /// Everything that changes in `home` from now on.
    pub fn of(home: &Home) -> Self {
        let (sender, changes) = unbounded_channel();
        let note = move |event: &Event| {
            let text = |value: &Value| value.as_str().unwrap_or("gone").to_owned();
            let change = (
                text(&event.data["entity_id"]),
                text(&event.data["new_state"]["state"]),
            );
            let _ = sender.send(change);
        };
        Self {
            heard: changes,
            others: Vec::new(),
            _listening: home.bus().async_listen_dyn("state_changed", Arc::new(note)),
        }
    }

    /// The states `entity_id` has had until now, each one that is another one
    /// than the one before.
    pub fn so_far(&mut self, entity_id: &str) -> Vec<String> {
        while let Ok(change) = self.heard.try_recv() {
            self.others.push(change);
        }
        let all = std::mem::take(&mut self.others).into_iter();
        let (asked, others): (Vec<_>, _) = all.partition(|(id, _)| id == entity_id);
        self.others = others;
        let mut states: Vec<String> = asked.into_iter().map(|(_, state)| state).collect();
        states.dedup();
        states
    }
}

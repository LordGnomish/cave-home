// SPDX-License-Identifier: Apache-2.0
//! The hub of a test: a home in a folder of its own, and the KNX installation
//! in it.

use crate::interface::Interface;
use crate::support::{TestError, TestResult, within};
use cave_home_hub::{Clock, Event, Home, HomeConfig, ListenerHandle, State};
use cave_home_knx::home::{Knx, KnxConfig, Pace};
use cave_home_knx::installation;
use cave_home_knx::line::{LineConfig, Times, Way};
use serde_json::{Value, json};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-knx-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn home(&self) -> Result<Home, TestError> {
        let config = HomeConfig {
            data_dir: self.0.clone(),
        };
        let clock = Clock::system().in_zone("UTC")?;
        Ok(Home::prepare(config)?.with_clock(clock).start())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How the hub gets to `way`. An interface that is gone is called again soon.
pub fn config(way: Way, text: &str) -> Result<KnxConfig, TestError> {
    let installation = installation::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    Ok(KnxConfig {
        line: LineConfig {
            way,
            times: Times {
                answer: Duration::from_secs(2),
                description: Duration::from_millis(200),
                first_pause: Duration::from_millis(10),
                longest_pause: Duration::from_millis(50),
                ..Times::default()
            },
        },
        installation,
        pace: Pace {
            answer: Duration::from_millis(500),
            check: Duration::from_millis(50),
        },
    })
}

pub struct Hub {
    pub home: Home,
    pub knx: Option<Knx>,
    _scratch: Scratch,
}

impl Hub {
    /// A home with the things in `text`, connected to `interface`.
    pub async fn start(interface: &Interface, text: &str) -> Result<Self, TestError> {
        let hub = Self::start_with(config(interface.way(), text)?)?;
        interface.opened(1).await?;
        hub.until("everything is there", |hub| {
            let mut all = hub.home.states().all(None).into_iter();
            !all.any(|state| state.state == "unavailable")
        })
        .await?;
        Ok(hub)
    }

    pub fn start_with(config: KnxConfig) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let home = scratch.home()?;
        let knx = Knx::start(config, home.clone())?;
        Ok(Self {
            home,
            knx: Some(knx),
            _scratch: scratch,
        })
    }

    pub async fn stop(mut self) -> TestResult {
        if let Some(knx) = self.knx.take() {
            within("the stop of KNX", knx.stop()).await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        Ok(())
    }

    pub fn state(&self, entity_id: &str) -> Option<String> {
        let state = self.home.states().get(entity_id)?;
        Some(state.state)
    }

    /// The attributes of `entity_id` without its name.
    pub fn attributes(&self, entity_id: &str) -> Value {
        let state = self.home.states().get(entity_id);
        let attributes = state.map(|state| state.attributes);
        json!(attributes.map(|mut attributes| {
            attributes.remove("friendly_name");
            attributes
        }))
    }

    /// Wait until `is_so`.
    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn(&Self) -> bool + Send + Sync,
    ) -> TestResult {
        let news = Arc::new(Notify::new());
        let teller = news.clone();
        let tell = Arc::new(move |_: &Event| teller.notify_one());
        let _listening = self.home.bus().async_listen_dyn("*", tell);
        within(what, async {
            while !is_so(self) {
                news.notified().await;
            }
        })
        .await
        .map_err(|error| {
            let states = self.home.states().all(None);
            let shown: Vec<_> = states
                .into_iter()
                .map(|state: State| (state.entity_id, state.state, state.attributes))
                .collect();
            format!("{error}; the home has {shown:?}").into()
        })
    }

    pub async fn until_it_is(&self, entity_id: &str, state: &str) -> TestResult {
        let what = format!("{entity_id} is {state}");
        self.until(&what, |hub| hub.state(entity_id).as_deref() == Some(state))
            .await
    }

    /// Wait until the attribute `name` of `entity_id` is `value`.
    pub async fn until_it_has(&self, entity_id: &str, name: &str, value: Value) -> TestResult {
        let what = format!("{name} of {entity_id} is {value}");
        self.until(&what, |hub| hub.attributes(entity_id)[name] == value)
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

    /// The error of a call that does not work.
    pub async fn refusal(
        &self,
        service: &str,
        entity_id: &str,
        data: Value,
    ) -> Result<String, TestError> {
        match self.call(service, entity_id, data).await {
            Ok(()) => Err(format!("{service} worked for {entity_id}").into()),
            Err(error) => Ok(error.to_string()),
        }
    }
}

/// The states an entity has, as they change.
pub struct Changes {
    changes: UnboundedReceiver<String>,
    _listening: ListenerHandle,
}

impl Changes {
    pub fn of(home: &Home, entity_id: &str) -> Self {
        let (sender, changes) = unbounded_channel();
        let entity_id = entity_id.to_owned();
        let note = move |event: &Event| {
            if event.data["entity_id"] == entity_id.as_str() {
                let state = event.data["new_state"]["state"].as_str();
                let _ = sender.send(state.unwrap_or("gone").to_owned());
            }
        };
        Self {
            changes,
            _listening: home.bus().async_listen_dyn("state_changed", Arc::new(note)),
        }
    }

    /// The states until now, each one once in a row.
    pub fn so_far(&mut self) -> Vec<String> {
        let mut states = Vec::new();
        while let Ok(state) = self.changes.try_recv() {
            if states.last() != Some(&state) {
                states.push(state);
            }
        }
        states
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home in a folder of its own, and the adapter with
//! the devices of the test.

use cave_home_hub::{Event, HassError, Home, HomeConfig, ListenerHandle};
use cave_home_shelly::{
    Changes as Door, Language, Pace, Shelly, ShellyConfig, ShellyDevice, Trouble,
};
use serde_json::{Value, json};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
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
const WAIT: Duration = Duration::from_secs(30);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// An address of this computer for one device alone, with a port that is free.
/// While a device has no power, no other one can get its port: the devices of
/// other tests, also of those that run at the same time, have other addresses.
pub fn own_address() -> SocketAddr {
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let part = |number: u32, count: u32| u8::try_from(number % count).unwrap_or_default();
    let place = [
        127,
        part(std::process::id(), 250) + 2,
        part(number / 250, 250),
        part(number, 250) + 1,
    ];
    (place, 0).into()
}

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-shelly-test-{}-{number}", std::process::id());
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

/// Short pauses, and as much time for an answer as in a home: a busy computer
/// is no reason for a device to be gone.
pub fn quick() -> Pace {
    Pace {
        ask: Duration::from_millis(50),
        moving: Duration::from_millis(20),
        settle: Duration::from_millis(20),
        first_pause: Duration::from_millis(10),
        longest_pause: Duration::from_millis(80),
        wrong_password: Duration::from_millis(100),
        ..Pace::default()
    }
}

/// The same for a device that says nothing at all: nobody waits long for it.
pub fn impatient() -> Pace {
    Pace {
        answer: Duration::from_millis(500),
        look: Duration::from_millis(100),
        ..quick()
    }
}

/// A running home with the adapter.
pub struct Hub {
    pub home: Home,
    pub adapter: Option<Shelly>,
    pub scratch: Scratch,
}

/// The settings for these devices, with both doors open on this computer.
pub fn settings(devices: Vec<ShellyDevice>) -> Result<ShellyConfig, TestError> {
    Ok(ShellyConfig {
        devices,
        pace: quick(),
        visitors: Some("127.0.0.1:0".parse()?),
        changes: Some(Door {
            listen: "127.0.0.1:0".parse()?,
            networks: Vec::new(),
        }),
        ..ShellyConfig::default()
    })
}

impl Hub {
    /// A home with nothing in it.
    pub fn empty() -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        Ok(Self {
            home: home(&scratch)?,
            adapter: None,
            scratch,
        })
    }

    /// A home with these devices.
    pub fn with(devices: Vec<ShellyDevice>) -> Result<Self, TestError> {
        Self::set_up(settings(devices)?)
    }

    pub fn set_up(config: ShellyConfig) -> Result<Self, TestError> {
        let mut hub = Self::empty()?;
        hub.look_after(config)?;
        Ok(hub)
    }

    /// The same, in another language.
    pub fn speaking(devices: Vec<ShellyDevice>, language: Language) -> Result<Self, TestError> {
        Self::set_up(ShellyConfig {
            language,
            ..settings(devices)?
        })
    }

    /// Start the adapter.
    pub fn look_after(&mut self, config: ShellyConfig) -> TestResult {
        self.adapter = Some(Shelly::start(config, &self.home)?);
        Ok(())
    }

    /// Where battery sensors find it.
    pub fn visitors(&self) -> Result<SocketAddr, TestError> {
        let adapter = self.adapter.as_ref().ok_or("there is no adapter")?;
        adapter
            .visitors_at()
            .ok_or_else(|| "the door is shut".into())
    }

    /// Where older devices tell of changes.
    pub fn changes(&self) -> Result<SocketAddr, TestError> {
        let adapter = self.adapter.as_ref().ok_or("there is no adapter")?;
        adapter
            .changes_at()
            .ok_or_else(|| "the door is shut".into())
    }

    /// Stop the adapter, and wait until it has stopped.
    pub async fn stop_adapter(&mut self) -> TestResult {
        let adapter = self.adapter.take().ok_or("there is no adapter")?;
        within("the stop of the adapter", adapter.stop()).await
    }

    /// Stop both, and start the home again with what it knows.
    pub async fn restart(mut self) -> Result<Self, TestError> {
        self.stop_adapter().await?;
        self.restart_home().await
    }

    /// The same for one whose adapter has been stopped.
    pub async fn restart_home(mut self) -> Result<Self, TestError> {
        within("the stop of the home", self.home.stop()).await??;
        self.home = home(&self.scratch)?;
        Ok(self)
    }

    /// Stop everything.
    pub async fn stop(mut self) -> TestResult {
        if self.adapter.is_some() {
            self.stop_adapter().await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        Ok(())
    }

    /// The state of `entity_id`, if the home knows it.
    pub fn state(&self, entity_id: &str) -> Option<String> {
        let state = self.home.states().get(entity_id)?;
        Some(state.state)
    }

    /// One attribute of `entity_id`, `null` if there is none.
    pub fn attribute(&self, entity_id: &str, name: &str) -> Value {
        let state = self.home.states().get(entity_id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    /// All attributes of `entity_id`.
    pub fn attributes(&self, entity_id: &str) -> Value {
        json!(
            self.home
                .states()
                .get(entity_id)
                .map(|state| state.attributes)
        )
    }

    /// The device of `entity_id` in the list of the home, without its number.
    pub fn device(&self, entity_id: &str) -> Result<Value, TestError> {
        let entity = self.home.entities().get(entity_id).ok_or("no entity")?;
        let device = entity.device_id.ok_or("no device")?;
        let mut device = json!(self.home.devices().get(&device));
        let fields = device.as_object_mut().ok_or("no device")?;
        fields.remove("id");
        if let Some(whole) = fields.remove("via_device_id") {
            let whole = whole.as_str().and_then(|id| self.home.devices().get(id));
            fields.insert("part_of".to_owned(), json!(whole.map(|whole| whole.name)));
        }
        Ok(device)
    }

    /// Every entity and its state.
    pub fn shown(&self) -> Vec<(String, String)> {
        let states = self.home.states().all(None).into_iter();
        states.map(|state| (state.entity_id, state.state)).collect()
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
        within(what, async {
            while !is_so(self) {
                news.notified().await;
            }
        })
        .await
        .map_err(|error| format!("{error}; the home has {:?}", self.shown()).into())
    }

    /// What the matter is with the first device.
    pub fn trouble(&self) -> Option<Trouble> {
        self.adapter.as_ref()?.devices().first()?.trouble
    }

    pub async fn until_there_is_trouble(&self) -> TestResult {
        within("a trouble", async {
            while self.trouble().is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }

    pub async fn until_there_is_no_trouble(&self) -> TestResult {
        within("the end of the trouble", async {
            while self.trouble().is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }

    pub async fn until_it_has_trouble(&self, trouble: Trouble) -> TestResult {
        self.until_there_is_trouble().await?;
        let has = self.trouble();
        if has == Some(trouble) {
            Ok(())
        } else {
            Err(format!("{has:?} and not {trouble:?}").into())
        }
    }

    /// Wait until `entity_id` is in `state`.
    pub async fn until_it_is(&self, entity_id: &str, state: &str) -> TestResult {
        let what = format!("{entity_id} is {state}");
        self.until(&what, |hub| hub.state(entity_id).as_deref() == Some(state))
            .await
    }

    /// Wait until `entity_id` has `value` for `name`.
    pub async fn until_it_has(&self, entity_id: &str, name: &str, value: Value) -> TestResult {
        let what = format!("{entity_id} has {value} for {name}");
        self.until(&what, |hub| hub.attribute(entity_id, name) == value)
            .await
    }

    /// Call a service of the home for `entity_id`, with more in `data`.
    pub async fn call(
        &self,
        service: &str,
        entity_id: &str,
        mut data: Value,
    ) -> Result<(), HassError> {
        data["entity_id"] = json!(entity_id);
        call(self.home.clone(), service.to_owned(), data).await
    }

    /// The same, and what the caller is told when it does not work.
    pub async fn refused(
        &self,
        service: &str,
        entity_id: &str,
        data: Value,
    ) -> Result<String, TestError> {
        let answer = self.call(service, entity_id, data).await;
        let error = answer.err().ok_or("it has worked")?;
        Ok(error.to_string())
    }
}

fn home(scratch: &Scratch) -> Result<Home, TestError> {
    Ok(Home::start(HomeConfig {
        data_dir: scratch.path().to_owned(),
    })?)
}

/// Call `service` of `home`, as somebody who is not the test.
pub async fn call(home: Home, service: String, data: Value) -> Result<(), HassError> {
    let (domain, service) = service.split_once('.').unwrap_or_default();
    let call = home
        .services()
        .call(domain, service, Some(data), None, false);
    let answer = within("the call of a service", call).await;
    answer.map_err(|error| HassError::Other(error.to_string()))??;
    Ok(())
}

/// What the home shows, as it changes.
pub struct Changes {
    changes: UnboundedReceiver<(String, Value)>,
    _listening: ListenerHandle,
}

impl Changes {
    /// Everything that changes in `home` from now on.
    pub fn of(home: &Home) -> Self {
        Self::told_by(home, "state_changed")
    }

    /// Every event of this kind.
    pub fn told_by(home: &Home, event_type: &str) -> Self {
        let (sender, changes) = unbounded_channel();
        let note = move |event: &Event| {
            let id = event.data["entity_id"].as_str().unwrap_or_default();
            let _ = sender.send((id.to_owned(), event.data.clone()));
        };
        Self {
            changes,
            _listening: home.bus().async_listen_dyn(event_type, Arc::new(note)),
        }
    }

    /// The states `entity_id` has had until now, with their attributes.
    pub fn so_far(&mut self, entity_id: &str) -> Vec<Value> {
        let mut states = Vec::new();
        while let Ok((id, state)) = self.changes.try_recv() {
            if id == entity_id {
                states.push(state["new_state"].clone());
            }
        }
        states
    }

    /// What the next of the events says, if there has been one.
    pub fn data(&mut self) -> Option<Value> {
        Some(self.changes.try_recv().ok()?.1)
    }
}

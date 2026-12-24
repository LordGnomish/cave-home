// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a hub with the broker on 127.0.0.1 and a home in a
//! folder of its own.

use cave_home_hub::{Clock, Event, HassError, Home, HomeConfig, ListenerHandle};
use cave_home_hvac::home::{BridgeConfig, HeatPumpConfig, HeatPumps, Open3e, Pace, Table};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::Server;
use serde_json::{Value, json};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::JoinHandle;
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

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-hvac-test-{}-{number}", std::process::id());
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

/// Short pauses, and as much time for an answer as in a house: a busy computer
/// is no reason for a heat pump not to have done something.
pub fn quick() -> Pace {
    Pace {
        rest: Duration::from_millis(30),
        longest_rest: Duration::from_millis(400),
        between_writes: Duration::from_millis(10),
        ask_again: Duration::from_millis(50),
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(100),
        look_at_clock: Duration::from_millis(20),
        ..Pace::default()
    }
}

/// The same for a heat pump that does not do what it is told: nobody waits long
/// for it, and a busy computer has time enough for one that does.
pub fn impatient() -> Pace {
    Pace {
        answer: Duration::from_secs(3),
        ..quick()
    }
}

/// A running hub.
pub struct Hub {
    pub server: Arc<Server>,
    /// Where the bridge connects.
    pub address: SocketAddr,
    serving: JoinHandle<io::Result<()>>,
    pub home: Home,
    pub adapter: Option<HeatPumps>,
    pub scratch: Scratch,
}

impl Hub {
    /// Broker and home, without the adapter.
    pub async fn empty() -> Result<Self, TestError> {
        Self::by_clock(Clock::system()).await
    }

    pub async fn by_clock(clock: Clock) -> Result<Self, TestError> {
        crate::log::listen();
        let mut auth = Authenticator::default();
        // The sign-in at the broker is the program's.
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        let server = Arc::new(Server::new(Broker::new(BrokerConfig::default(), auth)));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let accepting = server.clone();
        let scratch = Scratch::new()?;
        Ok(Self {
            server,
            address,
            serving: tokio::spawn(async move { accepting.serve_tcp(listener).await }),
            home: home(&scratch, clock)?,
            adapter: None,
            scratch,
        })
    }

    /// With the heat pump that `Open3E` brings.
    pub async fn with_open3e() -> Result<Self, TestError> {
        let mut hub = Self::empty().await?;
        hub.look_after(vec![Open3e::default().table()], quick())
            .await?;
        Ok(hub)
    }

    /// Start the adapter for `heat_pumps`.
    pub async fn look_after(&mut self, heat_pumps: Vec<Table>, pace: Pace) -> TestResult {
        let config = self.config(heat_pumps, pace).await?;
        self.start(config).await
    }

    pub async fn config(
        &self,
        heat_pumps: Vec<Table>,
        pace: Pace,
    ) -> Result<HeatPumpConfig, TestError> {
        Ok(HeatPumpConfig {
            bridge: Some(BridgeConfig {
                client: self.server.local_client("heat-pumps").await?,
                heat_pumps,
            }),
            pace,
            ..HeatPumpConfig::new(self.scratch.path())
        })
    }

    pub async fn start(&mut self, config: HeatPumpConfig) -> TestResult {
        self.adapter = Some(HeatPumps::start(config, &self.home).await?);
        Ok(())
    }

    /// Stop the adapter, and wait until it has stopped.
    pub async fn stop_adapter(&mut self) -> TestResult {
        let adapter = self.adapter.take().ok_or("there is no adapter")?;
        within("the stop of the adapter", adapter.stop()).await
    }

    /// Stop the adapter and the home, and start the home again with what it
    /// knows, by `clock`.
    pub async fn restart(&mut self, clock: Clock) -> TestResult {
        if self.adapter.is_some() {
            self.stop_adapter().await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        self.home = home(&self.scratch, clock)?;
        Ok(())
    }

    /// Stop everything.
    pub async fn stop(mut self) -> TestResult {
        if self.adapter.is_some() {
            self.stop_adapter().await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        within("the stop of the broker", self.server.stop()).await?;
        within("the end of the listener", self.serving).await???;
        Ok(())
    }

    /// Somebody at the broker publishes this.
    pub async fn says(&self, topic: &str, payload: &str) -> TestResult {
        let neighbour = self.server.local_client("neighbour").await?;
        let publisher = neighbour.publisher();
        publisher
            .publish(topic, payload.to_owned(), QoS::AtMostOnce)
            .await?;
        Ok(())
    }

    /// The state of `entity_id`, if the home knows it.
    pub fn state(&self, entity_id: &str) -> Option<String> {
        Some(self.home.states().get(entity_id)?.state)
    }

    /// One attribute of `entity_id`, `null` if there is none.
    pub fn attribute(&self, entity_id: &str, name: &str) -> Value {
        let state = self.home.states().get(entity_id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    /// All attributes of `entity_id`.
    pub fn attributes(&self, entity_id: &str) -> Value {
        let state = self.home.states().get(entity_id);
        json!(state.map(|state| state.attributes))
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
    pub async fn call(&self, service: &str, entity_id: &str, data: Value) -> Result<(), HassError> {
        call(self.home.clone(), service, entity_id, data).await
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

fn home(scratch: &Scratch, clock: Clock) -> Result<Home, TestError> {
    let config = HomeConfig {
        data_dir: scratch.path().to_owned(),
    };
    Ok(Home::prepare(config)?.with_clock(clock).start())
}

/// Call `service` of `home`, as somebody who is not the test.
pub async fn call(
    home: Home,
    service: &str,
    entity_id: &str,
    mut data: Value,
) -> Result<(), HassError> {
    data["entity_id"] = json!(entity_id);
    let (domain, service) = service.split_once('.').unwrap_or_default();
    let call = home
        .services()
        .call(domain, service, Some(data), None, false);
    let answer = within("the call of a service", call).await;
    answer.map_err(|error| HassError::Other(error.to_string()))??;
    Ok(())
}

/// What the home shows, as it changes: entity ids and states.
pub struct Changes {
    changes: UnboundedReceiver<(String, String)>,
    _listening: ListenerHandle,
}

impl Changes {
    /// Everything that changes in `home` from now on.
    pub fn of(home: &Home) -> Self {
        Self::told_by(home, "state_changed")
    }

    /// Everything that is reported once more and is the same as before.
    pub fn repeated(home: &Home) -> Self {
        Self::told_by(home, "state_reported")
    }

    /// What `entity_id` has for `name` from now on.
    pub fn attribute(home: &Home, entity_id: &str, name: &str) -> Values {
        let (sender, values) = unbounded_channel();
        let (entity_id, name) = (entity_id.to_owned(), name.to_owned());
        let note = move |event: &Event| {
            if event.data["entity_id"] == entity_id.as_str() {
                let value = event.data["new_state"]["attributes"][&name].clone();
                let _ = sender.send(value);
            }
        };
        Values {
            values,
            _listening: home.bus().async_listen_dyn("state_changed", Arc::new(note)),
        }
    }

    fn told_by(home: &Home, event_type: &str) -> Self {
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
            changes,
            _listening: home.bus().async_listen_dyn(event_type, Arc::new(note)),
        }
    }

    /// The states `entity_id` has had until now.
    pub fn so_far(&mut self, entity_id: &str) -> Vec<String> {
        let mut states = Vec::new();
        while let Ok((id, state)) = self.changes.try_recv() {
            if id == entity_id {
                states.push(state);
            }
        }
        states
    }
}

/// The values of one attribute, as they change.
pub struct Values {
    values: UnboundedReceiver<Value>,
    _listening: ListenerHandle,
}

impl Values {
    /// Those until now.
    pub fn values(&mut self) -> Vec<Value> {
        let mut values = Vec::new();
        while let Ok(value) = self.values.try_recv() {
            values.push(value);
        }
        values
    }
}

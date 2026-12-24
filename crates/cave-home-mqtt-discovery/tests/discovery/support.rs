// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a hub with a broker, a home in a folder of its own and
//! the adapter, and devices that speak to the broker.

use cave_home_hub::{Event, Home, HomeConfig, ListenerHandle};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{LocalClient, Server};
use cave_home_mqtt_discovery::{MqttDiscovery, Settings};
use serde_json::{Value, json};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`]. The time
/// is that on the wall: a test may have stopped the clock of the runtime.
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    let (over, is_over) = tokio::sync::oneshot::channel::<()>();
    let (done, is_done) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if is_done.recv_timeout(WAIT) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            let _ = over.send(());
        }
    });
    let result = tokio::select! {
        result = step => Ok(result),
        Ok(()) = is_over => {
            Err(format!("{what}: not within {} seconds", WAIT.as_secs()).into())
        }
    };
    drop(done);
    result
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-discovery-test-{}-{number}", std::process::id());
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

/// A broker that lets every device in.
pub fn broker() -> Server {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

/// A running hub.
pub struct Hub {
    pub server: Arc<Server>,
    pub home: Home,
    pub adapter: Option<MqttDiscovery>,
}

impl Hub {
    /// Broker, home and adapter, with the data in `scratch`.
    pub async fn start(scratch: &Scratch) -> Result<Self, TestError> {
        Self::start_on(scratch, Arc::new(broker())).await
    }

    pub async fn start_on(scratch: &Scratch, server: Arc<Server>) -> Result<Self, TestError> {
        let mut hub = Self::without_adapter(scratch, server)?;
        hub.listen().await?;
        Ok(hub)
    }

    pub fn without_adapter(scratch: &Scratch, server: Arc<Server>) -> Result<Self, TestError> {
        Ok(Self {
            server,
            home: scratch.home()?,
            adapter: None,
        })
    }

    /// Start the adapter.
    pub async fn listen(&mut self) -> TestResult {
        let settings = Settings {
            locks: Some(true),
            ..Settings::default()
        };
        self.listen_with(settings).await
    }

    pub async fn listen_with(&mut self, settings: Settings) -> TestResult {
        let client = self.server.local_client("discovery").await?;
        let adapter = MqttDiscovery::start_with(client, self.home.clone(), settings).await?;
        self.adapter = Some(adapter);
        Ok(())
    }

    /// Stop the adapter, and wait until it has stopped.
    pub async fn stop_listening(&mut self) -> TestResult {
        let adapter = self.adapter.take().ok_or("there is no adapter")?;
        within("the stop of the adapter", adapter.stop()).await
    }

    /// Stop everything in the order in which the program does.
    pub async fn stop(mut self) -> TestResult {
        self.stop_listening().await?;
        within("the stop of the home", self.home.stop()).await??;
        within("the stop of the broker", self.server.stop()).await
    }

    /// Somebody at the broker, by the name `name`.
    pub async fn device(&self, name: &str) -> Result<Device, TestError> {
        Ok(Device(self.server.local_client(name).await?))
    }

    /// The state of `entity_id`, if the home knows it.
    pub fn state(&self, entity_id: &str) -> Option<String> {
        Some(self.home.states().get(entity_id)?.state)
    }

    pub fn attribute(&self, entity_id: &str, name: &str) -> Value {
        let state = self.home.states().get(entity_id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    /// The ids of all entities the home knows.
    pub fn ids(&self) -> Vec<String> {
        let entities = self.home.entities().list();
        let ids = entities.into_iter().map(|entity| entity.entity_id);
        ids.collect()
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
        .map_err(|error| {
            let states = self.home.states().all(None).into_iter();
            let states = states.map(|state| (state.entity_id, state.state));
            let shown: Vec<(String, String)> = states.take(20).collect();
            format!("{error}; the home has {shown:?}").into()
        })
    }

    /// Wait until `entity_id` is in `state`.
    pub async fn until_it_is(&self, entity_id: &str, state: &str) -> TestResult {
        let what = format!("{entity_id} is {state}");
        self.until(&what, |hub| hub.state(entity_id).as_deref() == Some(state))
            .await
    }

    /// Wait until the home does not know `entity_id`.
    pub async fn until_it_is_gone(&self, entity_id: &str) -> TestResult {
        let what = format!("{entity_id} is gone");
        self.until(&what, |hub| hub.state(entity_id).is_none())
            .await
    }

    /// Call a service of the home, with `data`.
    pub async fn call(&self, service: &str, data: Value) -> TestResult {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        let services = self.home.services();
        let call = services.call(domain, service, Some(data), None, false);
        within("the call of a service", call).await??;
        Ok(())
    }

    /// The error of a call that is one.
    pub async fn refused(&self, service: &str, data: Value) -> Result<String, TestError> {
        match self.call(service, data).await {
            Ok(()) => Err(format!("{service} was done").into()),
            Err(error) => Ok(error.to_string()),
        }
    }
}

/// Somebody at the broker: a device, or a program that speaks for some.
pub struct Device(LocalClient);

impl Device {
    pub async fn say(&self, topic: &str, payload: impl ToString + Send) -> TestResult {
        let publisher = self.0.publisher();
        let payload = payload.to_string();
        publisher.publish(topic, payload, QoS::AtMostOnce).await?;
        Ok(())
    }

    /// The same, to be kept for those who come later.
    pub async fn say_for_later(&self, topic: &str, payload: impl ToString + Send) -> TestResult {
        let publisher = self.0.publisher();
        let payload = payload.to_string();
        publisher
            .publish_retained(topic, payload, QoS::AtMostOnce)
            .await?;
        Ok(())
    }

    pub async fn listen(&self, filter: &str) -> TestResult {
        self.0.subscribe(filter).await?;
        Ok(())
    }

    /// The next message it hears: its topic and its payload.
    pub async fn hear(&mut self) -> Result<(String, String), TestError> {
        let message = within("a message", self.0.next()).await?;
        let message = message.ok_or("the broker has ended")?;
        Ok((message.topic, String::from_utf8(message.payload.to_vec())?))
    }
}

/// What a lamp says about itself. Its name and all its topics are `name`.
pub fn lamp(name: &str) -> Value {
    json!({
        "~": name,
        "schema": "json",
        "command_topic": "~/set",
        "state_topic": "~/state",
        "availability_topic": "~/there",
        "brightness": true,
        "unique_id": format!("{name}-light"),
        "name": null,
        "device": {
            "identifiers": [name],
            "name": name,
            "manufacturer": "Example",
            "model": "Lamp",
            "suggested_area": "Hall",
        },
    })
}

/// Where a lamp says it.
pub fn place(name: &str) -> String {
    format!("homeassistant/light/{name}/config")
}

/// Have a lamp introduce itself, say that it is there and off, and listen.
pub async fn plug_in(hub: &Hub, name: &str) -> Result<Device, TestError> {
    let device = hub.device(name).await?;
    device.listen(&format!("{name}/set")).await?;
    device.say_for_later(&place(name), lamp(name)).await?;
    device
        .say_for_later(&format!("{name}/state"), json!({ "state": "OFF" }))
        .await?;
    device
        .say_for_later(&format!("{name}/there"), "online")
        .await?;
    hub.until_it_is(&format!("light.hall_{name}"), "off")
        .await?;
    Ok(device)
}

/// What the home shows, as it changes.
pub struct Changes {
    changes: UnboundedReceiver<(String, String)>,
    _listening: ListenerHandle,
}

impl Changes {
    /// Every event `event_type` in `home` from now on.
    pub fn of(home: &Home, event_type: &str) -> Self {
        let (sender, changes) = unbounded_channel();
        let note = move |event: &Event| {
            let text = |value: &Value| value.as_str().unwrap_or("gone").to_owned();
            let _ = sender.send((
                text(&event.data["entity_id"]),
                text(&event.data["new_state"]["state"]),
            ));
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

/// The time something takes, on the wall.
pub struct Watch(Instant);

impl Watch {
    pub fn start() -> Self {
        Self(Instant::now())
    }

    pub fn time(&self) -> Duration {
        self.0.elapsed()
    }
}

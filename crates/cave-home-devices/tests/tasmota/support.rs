// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a hub with the broker on 127.0.0.1, a home in a
//! folder of its own and the adapter between the two.

use cave_home_devices::tasmota::Tasmota;
use cave_home_hub::{Context, Event, EventOrigin, Home, HomeConfig, ListenerHandle, State};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{LocalClient, Server};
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
const WAIT: Duration = Duration::from_secs(60);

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
        let name = format!("cave-home-devices-test-{}-{number}", std::process::id());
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

/// A broker that lets every device in. The sign-in is the program's.
pub fn broker() -> Server {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

/// A running hub.
pub struct Hub {
    pub server: Arc<Server>,
    /// Where the devices connect.
    pub address: SocketAddr,
    serving: JoinHandle<io::Result<()>>,
    pub home: Home,
    pub adapter: Option<Tasmota>,
}

impl Hub {
    /// Broker, home and adapter, with the data in `scratch`.
    pub async fn start(scratch: &Scratch) -> Result<Self, TestError> {
        let mut hub = Self::without_adapter(scratch, broker()).await?;
        hub.listen().await?;
        Ok(hub)
    }

    /// The same without the adapter, on `server`.
    pub async fn without_adapter(scratch: &Scratch, server: Server) -> Result<Self, TestError> {
        let server = Arc::new(server);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let accepting = server.clone();
        Ok(Self {
            server,
            address,
            serving: tokio::spawn(async move { accepting.serve_tcp(listener).await }),
            home: scratch.home()?,
            adapter: None,
        })
    }

    /// Start the adapter.
    pub async fn listen(&mut self) -> TestResult {
        let client = self.server.local_client("tasmota").await?;
        self.adapter = Some(Tasmota::start(client, self.home.clone()).await?);
        Ok(())
    }

    /// Stop the adapter, and wait until it has stopped.
    pub async fn stop_listening(&mut self) -> TestResult {
        let adapter = self.adapter.take().ok_or("there is no adapter")?;
        within("the stop of the adapter", adapter.stop()).await
    }

    /// Stop everything in the order in which the program does.
    pub async fn stop(mut self) -> TestResult {
        if self.adapter.is_some() {
            self.stop_listening().await?;
        }
        within("the stop of the home", self.home.stop()).await??;
        self.stop_broker().await
    }

    /// Stop the broker: every device loses its connection.
    pub async fn stop_broker(self) -> TestResult {
        within("the stop of the broker", self.server.stop()).await?;
        within("the end of the listener", self.serving).await???;
        Ok(())
    }

    /// Somebody else at the broker publishes this.
    pub async fn says(&self, topic: &str, payload: &str) -> TestResult {
        let neighbour = self.server.local_client("neighbour").await?;
        let publisher = neighbour.publisher();
        publisher
            .publish(topic, payload.to_owned(), QoS::AtMostOnce)
            .await?;
        Ok(())
    }

    /// The same, to be kept for those who subscribe later.
    pub async fn says_for_later(&self, topic: &str, payload: &str) -> TestResult {
        let neighbour = self.server.local_client("neighbour").await?;
        let publisher = neighbour.publisher();
        publisher
            .publish_retained(topic, payload.to_owned(), QoS::AtMostOnce)
            .await?;
        Ok(())
    }

    /// Somebody who hears everything that is published on the topics that
    /// match `filter`, from now on.
    pub async fn listener(&self, filter: &str) -> Result<Ear, TestError> {
        let client = self.server.local_client("ear").await?;
        client.subscribe(filter).await?;
        Ok(Ear(client))
    }

    /// The state of `entity_id`, if the home knows it.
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

    /// The ids of all entities the home knows.
    pub fn ids(&self) -> Vec<String> {
        let entities = self.home.entities().list();
        entities
            .into_iter()
            .map(|entity| entity.entity_id)
            .collect()
    }

    /// The state of the first output of the device with the address `address`,
    /// whatever it is called.
    pub fn first_output_of(&self, address: &str) -> Option<State> {
        let unique_id = format!("{}-1", address.replace(':', ""));
        let mut known = self.home.entities().list().into_iter();
        let entity = known.find(|entity| entity.unique_id == unique_id)?;
        self.home.states().get(&entity.entity_id)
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

    /// Every entity and its state.
    fn shown(&self) -> Vec<(String, String)> {
        let states = self.home.states().all(None);
        states
            .into_iter()
            .map(
                |State {
                     entity_id, state, ..
                 }| (entity_id, state),
            )
            .collect()
    }

    /// Call a service of the home for `entity_id`, with more in `data`.
    pub async fn call(&self, service: &str, entity_id: &str, data: Value) -> TestResult {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        let mut data = data;
        data["entity_id"] = json!(entity_id);
        let call = self
            .home
            .services()
            .call(domain, service, Some(data), None, false);
        within("the call of a service", call).await??;
        Ok(())
    }
}

/// Hears what devices say, or what they are told and asked.
pub struct Ear(LocalClient);

impl Ear {
    /// The next message: its topic and its payload.
    pub async fn next(&mut self) -> Result<(String, String), TestError> {
        let message = within("a message", self.0.next())
            .await?
            .ok_or("the broker has ended")?;
        let payload = String::from_utf8(message.payload.to_vec())?;
        Ok((message.topic, payload))
    }
}

/// What the home shows, as it changes: entity ids and states, or `gone` for
/// one that is no longer there.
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

/// Wait until the automation `id` has run `times` times and can run again: a
/// rule runs once at a time (`mode: single` in Home Assistant).
pub async fn has_run(home: &Home, id: &str, times: u64) -> TestResult {
    let (sender, mut over) = unbounded_channel();
    let start = move |_: &Event| {
        let sender = sender.clone();
        tokio::spawn(async move { sender.send(()) });
    };
    let _listening = home.bus().async_listen_dyn("test", Arc::new(start));
    let run = async {
        let mut run = None;
        while run != Some(times) {
            run = home.automations().get(id).map(|rule| rule.run_count);
            // A run is counted in its last step. The home has one thread, so
            // that step is over when a new task has its turn.
            let (origin, context) = (EventOrigin::Local, Context::new());
            home.bus()
                .fire(Event::new("test".to_owned(), Value::Null, origin, context));
            over.recv().await.ok_or("the home has ended")?;
        }
        Ok(())
    };
    within("the end of a run", run).await?
}

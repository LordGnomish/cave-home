// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a hub with the broker on 127.0.0.1, a home in a folder
//! of its own and the adapter between the two.

use cave_home_hub::{Event, Home, HomeConfig, ListenerHandle, TestClock};
use cave_home_lock::home::{Nuki, NukiConfig, Pace};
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
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// The front door in the home.
pub const FRONT_DOOR: &str = "lock.front_door";

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// The time so many `seconds` ago, as a bridge and a lock write it.
pub fn ago(seconds: i64) -> Result<String, TestError> {
    let time = OffsetDateTime::now_utc() - time::Duration::seconds(seconds);
    let form = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]+00:00");
    Ok(time.format(form)?)
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-lock-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn config(&self) -> HomeConfig {
        HomeConfig {
            data_dir: self.path().to_owned(),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The name and the password of the devices of this home.
pub const SIGN_IN: (&str, &str) = ("home", "for-the-tests-only");

fn broker() -> Server {
    let mut auth = Authenticator::default();
    auth.add_user(SIGN_IN.0, SIGN_IN.1.as_bytes());
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

/// Times for tests: a home that is patient where nothing is to run out, and
/// looks at a bridge often.
pub fn pace() -> Pace {
    Pace {
        poll: Duration::from_millis(50),
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(50),
        trust: Duration::from_millis(400),
        ..Pace::default()
    }
}

/// A running hub.
pub struct Hub {
    server: Arc<Server>,
    /// Where the locks connect.
    pub address: SocketAddr,
    serving: JoinHandle<io::Result<()>>,
    pub home: Home,
    adapter: Option<Nuki>,
}

impl Hub {
    /// Broker, home and adapter, for locks that are connected themselves.
    pub async fn start(scratch: &Scratch) -> Result<Self, TestError> {
        Self::with(scratch, NukiConfig::default()).await
    }

    /// The same with more in `config`.
    pub async fn with(scratch: &Scratch, config: NukiConfig) -> Result<Self, TestError> {
        let home = Home::start(scratch.config())?;
        let mut hub = Self::without_adapter(home, broker()).await?;
        hub.listen(config).await?;
        Ok(hub)
    }

    /// The same with a broker that keeps only so many bytes for an adapter that
    /// is too slow.
    pub async fn forgetful(scratch: &Scratch, bytes: usize) -> Result<Self, TestError> {
        let home = Home::start(scratch.config())?;
        let server = broker().with_max_queued_bytes(bytes);
        let mut hub = Self::without_adapter(home, server).await?;
        hub.listen(NukiConfig::default()).await?;
        Ok(hub)
    }

    /// The same with a clock that the test turns.
    pub async fn at(scratch: &Scratch, hands: &TestClock) -> Result<Self, TestError> {
        let home = Home::prepare(scratch.config())?.with_clock(hands.clock());
        let mut hub = Self::without_adapter(home.start(), broker()).await?;
        hub.listen(NukiConfig::default()).await?;
        Ok(hub)
    }

    /// The home of `scratch` and a broker, before the adapter has started.
    pub async fn before(scratch: &Scratch) -> Result<Self, TestError> {
        Self::without_adapter(Home::start(scratch.config())?, broker()).await
    }

    async fn without_adapter(home: Home, server: Server) -> Result<Self, TestError> {
        let server = Arc::new(server);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let accepting = server.clone();
        Ok(Self {
            server,
            address,
            serving: tokio::spawn(async move { accepting.serve_tcp(listener).await }),
            home,
            adapter: None,
        })
    }

    /// Start the adapter.
    pub async fn listen(&mut self, config: NukiConfig) -> TestResult {
        let config = NukiConfig {
            broker: Some(self.server.local_client("nuki").await?),
            ..config
        };
        self.adapter = Some(Nuki::start(config, &self.home).await?);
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
        within("the stop of the broker", self.server.stop()).await?;
        within("the end of the listener", self.serving).await???;
        Ok(())
    }

    /// Somebody else at the broker publishes this, to be kept if `is_kept`.
    pub async fn says(&self, topic: &str, payload: &str, is_kept: bool) -> TestResult {
        let neighbour = self.neighbour().await?;
        let (publisher, payload) = (neighbour.publisher(), payload.to_owned());
        if is_kept {
            let sent = publisher.publish_retained(topic, payload, QoS::AtMostOnce);
            sent.await?;
        } else {
            publisher.publish(topic, payload, QoS::AtMostOnce).await?;
        }
        Ok(())
    }

    /// Somebody else at the broker.
    pub async fn neighbour(&self) -> Result<LocalClient, TestError> {
        Ok(self.server.local_client("neighbour").await?)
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

    /// The attribute `name` of the front door.
    pub fn has(&self, name: &str) -> Value {
        self.attributes(FRONT_DOOR)[name].clone()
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
    pub fn shown(&self) -> Vec<(String, String)> {
        let states = self.home.states().all(None);
        let states = states.into_iter();
        states.map(|state| (state.entity_id, state.state)).collect()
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

    /// The same for the front door, as something that can go on meanwhile.
    pub fn asks(&self, service: &'static str, data: Value) -> JoinHandle<TestResult> {
        let home = self.home.clone();
        let mut data = data;
        data["entity_id"] = json!(FRONT_DOOR);
        tokio::spawn(async move {
            let (domain, service) = service.split_once('.').ok_or("no service")?;
            let call = home
                .services()
                .call(domain, service, Some(data), None, false);
            within("the call of a service", call).await??;
            Ok(())
        })
    }
}

/// What a call that has failed says.
pub fn error(result: TestResult) -> String {
    result.map_or_else(|error| error.to_string(), |()| "it was done".to_owned())
}

/// The events of one kind, as they come.
pub struct Events {
    events: UnboundedReceiver<Value>,
    _listening: ListenerHandle,
}

impl Events {
    pub fn of(home: &Home, event_type: &str) -> Self {
        let (sender, events) = unbounded_channel();
        let note = move |event: &Event| {
            let _ = sender.send(event.data.clone());
        };
        Self {
            events,
            _listening: home.bus().async_listen_dyn(event_type, Arc::new(note)),
        }
    }

    pub async fn next(&mut self) -> Result<Value, TestError> {
        let event = within("an event", self.events.recv()).await?;
        event.ok_or_else(|| "no more events".into())
    }

    pub fn so_far(&mut self) -> Vec<Value> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// The states `entity_id` has had until now, from `state_changed`.
    pub fn states_of(&mut self, entity_id: &str) -> Vec<String> {
        let events = self.so_far().into_iter();
        events
            .filter(|event| event["entity_id"] == entity_id)
            .filter_map(|event| Some(event["new_state"]["state"].as_str()?.to_owned()))
            .collect()
    }
}

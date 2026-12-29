// SPDX-License-Identifier: Apache-2.0
//! The adapter from its start to its stop.

use crate::announcement::filters;
use crate::control::{Asked, Order};
use crate::devices::{Devices, Now, not_connected};
use crate::entity::Way;
use crate::origins::Origins;
use crate::wish::AskError;
use cave_home_hub::{Event, Home, ListenerHandle, Refused};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClient, LocalClientError, Message, Publisher};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::{JoinHandle, yield_now};
use tokio::time::{Instant, sleep_until};

/// How many orders of the home wait while the adapter is busy. Whoever has
/// another one waits until there is room.
const WAITING_ORDERS: usize = 16;

/// What the hub says about itself, and what it says when it ends
/// (`DEFAULT_PAYLOAD_AVAILABLE` and `DEFAULT_PAYLOAD_NOT_AVAILABLE`).
const HERE: &str = "online";
const GONE: &str = "offline";

/// How long the adapter waits before it asks for everything once more after it
/// has lost messages: the first time, and at the most. Each time it loses some
/// again it waits twice as long.
const SOON: Duration = Duration::from_secs(1);
const LATE: Duration = Duration::from_secs(600);

/// After so long without a loss it waits as at the first time.
const LONG_AGO: Duration = Duration::from_secs(3600);

/// Where devices introduce themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// What the topics of all announcements begin with.
    pub prefix: String,
    /// Where the hub says that it is there. Many devices then introduce
    /// themselves again and say how they are.
    pub status_topic: String,
    /// Whether locks are in the home. They have not been tried with what a real
    /// one says (ADR-016), so somebody has to ask for them. As long as nobody has said
    /// anything, those stay that the home has from before.
    pub locks: Option<bool>,
    /// Whose topics are whose.
    pub owners: Owners,
}

/// Says to which device a topic belongs, if that is one that nobody else speaks for.
type Owner = dyn Fn(&str) -> Option<String> + Send + Sync;

/// An announcement counts for topics that belong to whoever has made it. Without
/// anything here no topic belongs to anybody.
#[derive(Clone, Default)]
pub struct Owners(Option<Arc<Owner>>);

impl Owners {
    /// `owner` says to which device a topic, or a filter for topics, belongs.
    pub fn new(owner: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(owner)))
    }

    /// Whether `one` and `other` belong to the same device, or both to none.
    pub(crate) fn is_same(&self, one: &str, other: &str) -> bool {
        self.0
            .as_ref()
            .is_none_or(|owner| owner(one) == owner(other))
    }
}

impl fmt::Debug for Owners {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() { "Some" } else { "None" })
    }
}

impl PartialEq for Owners {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        }
    }
}

impl Eq for Owners {}

/// Those that devices have for Home Assistant if nobody changes them.
impl Default for Settings {
    fn default() -> Self {
        Self {
            prefix: "homeassistant".to_owned(),
            status_topic: "homeassistant/status".to_owned(),
            locks: None,
            owners: Owners::default(),
        }
    }
}

/// The devices of a home that introduce themselves, from the start to the
/// stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct MqttDiscovery {
    stop: oneshot::Sender<()>,
    /// One task for all devices, `None` when it is known to have ended.
    running: Option<JoinHandle<()>>,
}

impl MqttDiscovery {
    /// Listens on `client` and keeps `home` up to date until it is stopped or
    /// the broker ends. When this returns, whatever a device announces from
    /// now on is heard, and what the broker has kept is on its way.
    ///
    /// It runs on the runtime this is called on. Devices that were there
    /// before are found by what the broker has kept of them, so it does not
    /// matter when it is started.
    ///
    /// # Errors
    /// [`LocalClientError::Closed`]: the broker has been stopped already.
    pub async fn start(client: LocalClient, home: Home) -> Result<Self, LocalClientError> {
        Self::start_with(client, home, Settings::default()).await
    }

    /// The same with other topics than most devices have.
    ///
    /// # Errors
    /// Those of [`start`](Self::start), and [`LocalClientError::InvalidTopic`]
    /// or [`LocalClientError::InvalidFilter`] for `settings` that cannot be
    /// used.
    pub async fn start_with(
        client: LocalClient,
        home: Home,
        settings: Settings,
    ) -> Result<Self, LocalClientError> {
        let is_topic = |topic: &str| cave_home_mqtt::broker::topic::valid_topic_name(topic);
        if !is_topic(&settings.prefix) || !is_topic(&settings.status_topic) {
            return Err(LocalClientError::InvalidTopic);
        }
        let (orders, waiting) = mpsc::channel(WAITING_ORDERS);
        let (stop, stopped) = oneshot::channel();
        let mut devices = Devices::new(home.clone(), settings.prefix.clone(), orders);
        devices.locks = settings.locks;
        devices.owners = settings.owners;
        let folder = home.file_path().parent().unwrap_or_else(|| Path::new("."));
        let (origins, known) = Origins::open(folder);
        devices.know(&known);
        let news = Arc::new(Notify::new());
        let listening = listen(&home, news.clone());
        let mut running = Running {
            publisher: client.publisher(),
            client,
            devices,
            origins,
            to_ask_for: filters(&settings.prefix).collect(),
            places: filters(&settings.prefix).collect(),
            status_topic: settings.status_topic,
            has_said_hello: false,
            catch_up: None,
            patience: SOON,
            lost_at: None,
        };
        if let Err(error) = running.begin().await {
            drop(listening);
            return Err(error);
        }
        Ok(Self {
            stop,
            running: Some(tokio::spawn(async move {
                running.run(waiting, stopped, &news).await;
                drop(listening);
            })),
        })
    }

    /// Wait until it ends by itself, because the broker or the home has been
    /// stopped or because it has failed. Returns whether it has failed; it can
    /// be started again then. Whoever stops waiting changes nothing.
    pub async fn ended(&mut self) -> bool {
        let Some(running) = &mut self.running else {
            return false;
        };
        let ended = running.await;
        self.running = None;
        if let Err(error) = &ended {
            tracing::error!(
                target: "cave_home_mqtt_discovery",
                "the devices that introduce themselves ended: {error} — start your home again"
            );
        }
        ended.is_err()
    }

    /// Stop listening, and wait until nothing of it runs any more. The devices
    /// are told that the hub is gone, stay in the home and are `unavailable`.
    ///
    /// If the broker or the home has been stopped before, it has ended by
    /// itself or ends now.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        // Nobody hears it if it has ended already.
        let (rest, _) = oneshot::channel();
        let mut stopped = Self {
            stop: rest,
            running,
        };
        let _ = stop.send(());
        stopped.ended().await;
    }
}

/// Tell `news` when something is added to `home` or removed from it.
fn listen(home: &Home, news: Arc<Notify>) -> ListenerHandle {
    home.bus().async_listen_dyn(
        "state_changed",
        Arc::new(move |event: &Event| {
            let is_none = |state: &str| event.data.get(state).is_none_or(Value::is_null);
            if is_none("old_state") || is_none("new_state") {
                news.notify_one();
            }
        }),
    )
}

/// What the task of the adapter has.
struct Running {
    client: LocalClient,
    publisher: Publisher,
    devices: Devices,
    /// Where they were announced.
    origins: Origins,
    /// The filters for all announcements, and those the broker has still to be
    /// asked for.
    places: Vec<String>,
    to_ask_for: VecDeque<String>,
    status_topic: String,
    has_said_hello: bool,
    /// When everything is asked for once more, because messages got lost.
    catch_up: Option<Instant>,
    patience: Duration,
    /// When the last messages got lost.
    lost_at: Option<Instant>,
}

/// Whatever ends the adapter: nobody listens to the devices any more.
impl Drop for Running {
    fn drop(&mut self) {
        self.devices.leave();
    }
}

/// Something to do for the adapter.
enum Next {
    Stop,
    Order(Order),
    Look,
    Moment,
    Write,
    Written,
    Listener,
    Message(Message),
    Ask,
}

impl Running {
    /// Listen wherever something can be announced. What the broker has kept
    /// there is taken in at once, so that it does not all wait together.
    async fn begin(&mut self) -> Result<(), LocalClientError> {
        while !self.to_ask_for.is_empty() {
            self.ask_for_more().await?;
            loop {
                let message = tokio::select! {
                    biased;
                    message = self.client.next() => message,
                    () = std::future::ready(()) => None,
                };
                let Some(message) = message else {
                    break;
                };
                let mut heard = self.hear(&message).await;
                while heard.is_ok() && self.devices.is_hearing() {
                    yield_now().await;
                    heard = self.devices.hear_next(now());
                }
                if heard.is_err() {
                    // The home has stopped. The task ends with the next
                    // message.
                    break;
                }
            }
            yield_now().await;
        }
        Ok(())
    }

    /// Take in `message`. Those who listen have still to hear it.
    async fn hear(&mut self, message: &Message) -> Result<(), Refused> {
        self.note_missed(message.missed);
        let (topic, payload) = (&message.topic, &message.payload);
        let heard = self.devices.open(topic, payload, message.retained, now());
        self.listen().await;
        heard
    }

    /// Ask the broker for what somebody has begun to listen to. From then on
    /// everything a new thing says is heard.
    async fn listen(&mut self) {
        // It fails if the broker has ended. The next message says so as well.
        for filter in self.devices.routes.take_over() {
            // It is one for announcements as well.
            if self.places.contains(&filter) {
                continue;
            }
            let _ = self.client.unsubscribe(&filter).await;
        }
        while let Some(filter) = self.devices.routes.next_new() {
            let _ = self.client.subscribe(&filter).await;
        }
    }

    /// Everything the devices and the home want of each other, one after the
    /// other, until `stopped` resolves, or the broker or the home has ended.
    async fn run(
        mut self,
        mut orders: mpsc::Receiver<Order>,
        mut stopped: oneshot::Receiver<()>,
        news: &Notify,
    ) {
        loop {
            let moment = self.next_moment();
            let is_waiting = self.is_waiting();
            let is_hearing = self.devices.is_hearing();
            if std::mem::take(&mut self.devices.has_moved) {
                self.origins.has_changed();
            }
            let write = self.origins.due();
            // In this order: what somebody wants does not wait behind
            // everything the devices have to say, and the broker is asked for
            // more when there is nothing left of what it has sent. A message
            // goes to one listener after the other, with a look at all of this
            // in between.
            let next = tokio::select! {
                biased;
                _ = &mut stopped => Next::Stop,
                Some(order) = orders.recv() => Next::Order(order),
                () = news.notified() => Next::Look,
                () = until(moment) => Next::Moment,
                () = until(write) => Next::Write,
                () = self.origins.written() => Next::Written,
                () = yield_now(), if is_hearing => Next::Listener,
                message = self.client.next(), if !is_hearing => message.map_or(Next::Stop, Next::Message),
                () = std::future::ready(()), if is_waiting && !is_hearing => Next::Ask,
            };
            let done = match next {
                Next::Stop => break,
                Next::Order(order) => self.carry_out(order).await,
                Next::Look => {
                    self.devices.has_changed(now().0);
                    Ok(())
                }
                Next::Moment => {
                    let passed = self.pass();
                    self.listen().await;
                    passed
                }
                Next::Write => {
                    self.origins.write(self.devices.announced());
                    Ok(())
                }
                Next::Written => Ok(()),
                Next::Listener => self.devices.hear_next(now()),
                Next::Message(message) => self.hear(&message).await,
                Next::Ask => {
                    // It fails if the broker has ended. The next message says
                    // so as well.
                    let _ = self.ask_for_more().await;
                    Ok(())
                }
            };
            if done.is_err() {
                // The home has stopped.
                break;
            }
        }
        if self.has_said_hello {
            // The broker may have ended before.
            let _ = self.say(GONE).await;
        }
        if self.devices.has_moved {
            self.origins.has_changed();
        }
        self.origins.finish(|| self.devices.announced()).await;
    }

    fn next_moment(&self) -> Option<Instant> {
        let moment = self.devices.next_moment().map(Instant::from_std);
        moment.into_iter().chain(self.catch_up).min()
    }

    fn is_waiting(&self) -> bool {
        !self.has_said_hello || !self.to_ask_for.is_empty() || self.devices.routes.is_waiting()
    }

    /// Ask the broker for one more of the topics that it is to be asked for one
    /// after the other. When there is none left, say that the hub is there.
    async fn ask_for_more(&mut self) -> Result<(), LocalClientError> {
        // The announcements first: they say which topics there are.
        let filter = self.to_ask_for.pop_front();
        if let Some(filter) = filter.or_else(|| self.devices.routes.next_again()) {
            return self.client.subscribe(&filter).await;
        }
        if !self.has_said_hello {
            self.has_said_hello = true;
            self.say(HERE).await?;
        }
        Ok(())
    }

    /// It is kept, so that a device that connects later hears it as well.
    async fn say(&self, word: &'static str) -> Result<Accepted, LocalClientError> {
        let topic = &self.status_topic;
        self.publisher
            .publish_retained(topic, word, QoS::AtMostOnce)
            .await
    }

    /// `missed` messages got lost: what they said is asked for once more, some
    /// time later.
    fn note_missed(&mut self, missed: u64) {
        if missed == 0 {
            return;
        }
        let now = Instant::now();
        let before = self.lost_at.replace(now);
        if self.catch_up.is_none() {
            if before.is_none_or(|before| now - before >= LONG_AGO) {
                self.patience = SOON;
            }
            self.catch_up = Some(now + self.patience);
            self.patience = LATE.min(self.patience * 2);
        }
    }

    fn pass(&mut self) -> Result<(), Refused> {
        if self
            .catch_up
            .is_some_and(|catch_up| catch_up <= Instant::now())
        {
            self.catch_up = None;
            tracing::warn!(
                target: "cave_home_mqtt_discovery",
                "your devices said more at once than the hub could take in, so it asks for \
                 everything once more"
            );
            self.to_ask_for = self.places.iter().cloned().collect();
            self.devices.routes.ask_again();
            // What is not kept only the devices can say.
            self.has_said_hello = false;
        }
        self.devices.pass(now())
    }

    /// Do what `order` says, and answer whoever wants it.
    async fn carry_out(&mut self, order: Order) -> Result<(), Refused> {
        if order.is_given_up() {
            return Ok(());
        }
        let asked = match self.devices.ask(order.number, &order.wish, now()) {
            Ok(asked) => asked,
            Err(error) => {
                order.answer(Err(error));
                return Ok(());
            }
        };
        let told = self.tell(&asked).await;
        let done = if told.is_ok() {
            self.devices.was_told(asked.number, asked.then, now().0)
        } else {
            Ok(())
        };
        order.answer(told);
        done
    }

    /// Tell a device what is in `asked`, one after the other.
    ///
    /// The broker says whether anybody listens to a topic. If nobody does, the
    /// device is not there, whatever it said last. One that has heard a part of
    /// it is there.
    async fn tell(&self, asked: &Asked) -> Result<(), AskError> {
        let mut is_heard = false;
        for message in &asked.messages {
            let (topic, payload) = (&message.topic, message.payload.clone());
            let Way {
                qos,
                retain,
                clears,
                ..
            } = message.way;
            let publisher = message.way.counts_for.map_or_else(
                || self.publisher.clone(),
                |time| self.publisher.expiring_after(time),
            );
            let told = if retain {
                publisher.publish_retained(topic, payload, qos).await
            } else {
                publisher.publish(topic, payload, qos).await
            };
            match told {
                Ok(Accepted::NoSubscribers) if !retain => {}
                Ok(_) => {
                    is_heard = true;
                    if clears {
                        // It fails if the broker has ended, and keeps nothing then.
                        let _ = self.publisher.forget_retained(topic).await;
                    }
                }
                Err(error) => return Err(AskError::Unreachable(error.to_string())),
            }
        }
        if is_heard || asked.messages.is_empty() {
            Ok(())
        } else {
            Err(not_connected())
        }
    }
}

/// The time by the clock of the runtime, which tests can stop, and by that on
/// the wall.
fn now() -> Now {
    (Instant::now().into_std(), OffsetDateTime::now_utc())
}

/// Wait until `moment`, for ever if there is none.
async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => std::future::pending().await,
    }
}

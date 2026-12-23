// SPDX-License-Identifier: Apache-2.0
//! The adapter from its start to its stop.

use crate::announcement::filters;
use crate::control::{Asked, Order, Services, Whom, ask};
use crate::devices::{Devices, Now, not_connected};
use crate::wish::{AskError, Wish};
use cave_home_hub::{Event, Home, ListenerHandle, Refused};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClient, LocalClientError, Message, Publisher};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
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

/// Where devices introduce themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// What the topics of all announcements begin with.
    pub prefix: String,
    /// Where the hub says that it is there. Many devices then introduce
    /// themselves again and say how they are.
    pub status_topic: String,
}

/// Those that devices have for Home Assistant if nobody changes them.
impl Default for Settings {
    fn default() -> Self {
        Self {
            prefix: "homeassistant".to_owned(),
            status_topic: "homeassistant/status".to_owned(),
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
    orders: mpsc::Sender<Order>,
    /// One task for all devices.
    running: JoinHandle<()>,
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
        let devices = Devices::new(home.clone(), settings.prefix.clone(), orders.clone());
        let news = Arc::new(Notify::new());
        let listening = listen(&home, news.clone());
        let services = Services::add_to(&home, &orders);
        let mut running = Running {
            publisher: client.publisher(),
            client,
            devices,
            to_ask_for: filters(&settings.prefix).collect(),
            places: filters(&settings.prefix).collect(),
            status_topic: settings.status_topic,
            has_said_hello: false,
            catch_up: None,
            patience: SOON,
        };
        if let Err(error) = running.begin().await {
            drop(listening);
            services.remove_from(&home);
            return Err(error);
        }
        Ok(Self {
            stop,
            orders,
            running: tokio::spawn(async move {
                running.run(waiting, stopped, &news).await;
                drop(listening);
                services.remove_from(&home);
            }),
        })
    }

    /// Ask the device of the entity `entity_id` for `wish`.
    ///
    /// The services of the home are the way for everybody who does not need
    /// more: `light.turn_on` has no colors there yet, and this has.
    ///
    /// # Errors
    /// The device was not asked, and nothing has changed.
    pub async fn ask(&self, entity_id: &str, wish: Wish) -> Result<(), AskError> {
        ask(&self.orders, Whom::Entity(entity_id.to_owned()), wish).await
    }

    /// Stop listening, and wait until nothing of it runs any more. The devices
    /// are told that the hub is gone, stay in the home and are `unavailable`.
    ///
    /// If the broker or the home has been stopped before, it has ended by
    /// itself or ends now.
    pub async fn stop(self) {
        let Self {
            stop,
            orders,
            running,
        } = self;
        // Nobody hears it if it has ended already.
        let _ = stop.send(());
        drop(orders);
        if let Err(error) = running.await {
            tracing::error!(
                target: "cave_home_mqtt_discovery",
                "the devices that introduce themselves ended: {error}"
            );
        }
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
    /// The filters for all announcements, and those the broker has still to be
    /// asked for.
    places: Vec<String>,
    to_ask_for: VecDeque<String>,
    status_topic: String,
    has_said_hello: bool,
    /// When everything is asked for once more, because messages got lost.
    catch_up: Option<Instant>,
    patience: Duration,
}

/// Something to do for the adapter.
enum Next {
    Stop,
    Order(Order),
    Look,
    Moment,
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
                if self.hear(&message).await.is_err() {
                    // The home has stopped. The task ends with the next
                    // message.
                    break;
                }
            }
            tokio::task::yield_now().await;
        }
        Ok(())
    }

    async fn hear(&mut self, message: &Message) -> Result<(), Refused> {
        self.note_missed(message.missed);
        let (topic, payload) = (&message.topic, &message.payload);
        let heard = self.devices.hear(topic, payload, message.retained, now());
        self.listen().await;
        heard
    }

    /// Ask the broker for what somebody has begun to listen to. From then on
    /// everything a new thing says is heard.
    async fn listen(&mut self) {
        // It fails if the broker has ended. The next message says so as well.
        for filter in self.devices.routes.take_over() {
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
            // In this order: what somebody wants does not wait behind
            // everything the devices have to say, and the broker is asked for
            // more when there is nothing left of what it has sent.
            let next = tokio::select! {
                biased;
                _ = &mut stopped => Next::Stop,
                Some(order) = orders.recv() => Next::Order(order),
                () = news.notified() => Next::Look,
                () = until(moment) => Next::Moment,
                message = self.client.next() => message.map_or(Next::Stop, Next::Message),
                () = std::future::ready(()), if is_waiting => Next::Ask,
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
        self.devices.leave();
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

    async fn say(&self, word: &'static str) -> Result<Accepted, LocalClientError> {
        let topic = &self.status_topic;
        self.publisher.publish(topic, word, QoS::AtMostOnce).await
    }

    /// `missed` messages got lost: what they said is asked for once more, some
    /// time later.
    fn note_missed(&mut self, missed: u64) {
        if missed > 0 && self.catch_up.is_none() {
            self.catch_up = Some(Instant::now() + self.patience);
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
        let asked = match self.devices.ask(&order.whom, &order.wish, now()) {
            Ok(asked) => asked,
            Err(error) => {
                order.answer(Err(error));
                return Ok(());
            }
        };
        let is_one = !matches!(order.whom, Whom::Named { .. } | Whom::All { .. });
        let mut failed = Vec::new();
        let mut done = Ok(());
        for asked in asked {
            let asked = match asked {
                Ok(asked) => asked,
                Err(why) => {
                    failed.push(why);
                    continue;
                }
            };
            match self.tell(&asked).await {
                Ok(()) => {
                    let told = self.devices.was_told(asked.number, asked.then, now().0);
                    done = done.and(told);
                }
                Err(error) if is_one => {
                    order.answer(Err(error));
                    return done;
                }
                Err(error) => failed.push(format!("{}: {error}", asked.entity_id)),
            }
        }
        order.answer(if failed.is_empty() {
            Ok(())
        } else {
            Err(AskError::Several(failed.join("; ")))
        });
        done
    }

    /// Tell a device what is in `asked`, one after the other.
    ///
    /// The broker says whether anybody listens to a topic. If nobody does, the
    /// device is not there, whatever it said last.
    async fn tell(&self, asked: &Asked) -> Result<(), AskError> {
        for message in &asked.messages {
            let (topic, payload) = (&message.topic, message.payload.clone());
            let told = if message.retain {
                self.publisher
                    .publish_retained(topic, payload, message.qos)
                    .await
            } else {
                self.publisher.publish(topic, payload, message.qos).await
            };
            match told {
                Ok(Accepted::NoSubscribers) if !message.retain => return Err(not_connected()),
                Ok(_) => {}
                Err(error) => return Err(AskError::Unreachable(error.to_string())),
            }
        }
        Ok(())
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

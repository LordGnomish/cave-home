// SPDX-License-Identifier: Apache-2.0
//! Clients inside the process of the server.
//!
//! To the broker and to the registry a [`LocalClient`] is a client like
//! every other one: it has a session and an entry under its client
//! identifier. What differs is where its messages go, into a
//! [`Mailbox`](super::mailbox) instead of the queue of a connection's
//! writer. A request of it, a message or a subscription, is dealt with in
//! the task that makes it, under the lock of the registry, as a packet is
//! that the reader of a connection brings to the broker. So there is no task
//! that could be left over, and the answer is there when the call returns.

use super::mailbox::{Mailbox, Message, mailbox};
use super::{Destination, Hub, KeepAlive, Limits, Registration, State};
use crate::broker::Action;
use crate::packet::QoS;
use crate::v5::packet::{
    PacketV5, PublishV5, RetainHandling, SubAckV5, SubscribeV5, SubscriptionV5, UnsubAckV5,
    UnsubscribeV5,
};
use crate::v5::property::Property;
use crate::v5::reason::ReasonCode;
use bytes::Bytes;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;
use thiserror::Error;
use tokio::task::coop::consume_budget;

/// The largest packet the protocol has: one header byte, four bytes of
/// Remaining Length and 268 435 455 bytes of body (5.0 §2.1.4, 3.1.1
/// §2.2.3).
const LARGEST_PACKET: usize = 268_435_460;

/// How long an order counts that opens a door, a gate or a valve, or sets something
/// in motion: ten seconds ([`Publisher::expiring_after`]).
///
/// Whoever has given it stands there and waits for it. If it came later, a door
/// would open when nobody is there any more. Nuki recommends the same ten seconds
/// for its locks, and they leave time for five more attempts to reach a device that
/// has not acknowledged the first one.
pub const ORDER_LIFETIME: Duration = Duration::from_secs(10);

/// Why a [`LocalClient`] or a [`Publisher`] did not do what it was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum LocalClientError {
    /// There is a local client with this name. The name is free again as
    /// soon as that one is closed or dropped.
    #[error("there is already a client with this name")]
    NameInUse,
    /// The client has been closed or dropped, or the server has been
    /// stopped. This does not change any more.
    #[error("the client has been closed or the message broker has been stopped")]
    Closed,
    /// Not a topic name (5.0 and 3.1.1 §4.7.3): it is empty, longer than
    /// 65 535 bytes, or contains `+`, `#` or U+0000.
    #[error("this is not a topic a message can be published on")]
    InvalidTopic,
    /// Not a topic filter (5.0 and 3.1.1 §4.7.1, §4.7.3): it is empty, longer
    /// than 65 535 bytes, contains U+0000, or a wildcard stands where it may
    /// not.
    #[error("this is not a topic filter")]
    InvalidFilter,
    /// The message is larger than the server takes one from a device: the
    /// PUBLISH a 5.0 client would send for it is above the maximum packet
    /// size
    /// ([`Server::with_max_packet_size`](super::Server::with_max_packet_size)).
    #[error("the message is larger than the message broker takes")]
    TooLarge,
    /// The hook of the broker
    /// ([`BrokerHook`](crate::broker::hooks::BrokerHook)) rejected the
    /// message.
    #[error("the message was rejected")]
    Rejected,
}

/// The broker has taken a message.
///
/// It does not say that anybody has received it, and no `QoS` changes that:
/// between client and broker there is nothing a message could get lost on,
/// and what is between the broker and a device is the broker's to do. That a
/// device has done what it was told, it says itself, in a message of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accepted {
    /// The message is on its way to a client that is subscribed to the topic, which
    /// may be the publishing client itself. Or it waits for one that is away and
    /// whose session the broker keeps, which happens at `QoS` 1 and 2 only.
    ForSubscribers,
    /// There is no such client, and the message goes to nobody. A device a command
    /// is meant for is not connected then. A message that is to be retained is
    /// kept all the same.
    NoSubscribers,
}

/// A client of the broker inside the process of the
/// [`Server`](super::Server): how the program hears what devices publish,
/// and speaks to them.
///
/// ```no_run
/// # use cave_home_mqtt::packet::QoS;
/// # use cave_home_mqtt::runtime::{LocalClientError, Server};
/// # async fn listen(server: &Server) -> Result<(), LocalClientError> {
/// let mut hub = server.local_client("hub").await?;
/// hub.subscribe("stat/+/POWER").await?;
/// let commands = hub.publisher();
/// commands.publish("cmnd/lamp/POWER", "TOGGLE", QoS::AtLeastOnce).await?;
/// while let Some(message) = hub.next().await {
///     println!("{} says {:?}", message.topic, message.payload);
/// }
/// # Ok(())
/// # }
/// ```
///
/// [`Server::local_client`](super::Server::local_client) makes it. It needs
/// no sign-in, and the topic rules of the broker
/// ([`Authenticator`](crate::broker::auth::Authenticator)) do not apply to
/// it; its hook does. It has no Keep Alive and no Will.
///
/// # What it receives
///
/// * Every message on a topic it is subscribed to, once, whatever its
///   `QoS`, and in the order the broker took them.
/// * At a [`subscribe`](Self::subscribe) what the matching topics said last
///   before, if it was to be retained ([`Message::retained`]).
/// * The Will of a device whose connection ends without the DISCONNECT that
///   discards it: it is cut off, it lets its Keep Alive run out, or it
///   connects a second time (5.0 and 3.1.1 §3.1.2.5). Not when the server is
///   stopped.
/// * Its own messages only if it is subscribed to their topics.
///
/// # A client that is too slow
///
/// Messages wait until the client takes them with [`next`](Self::next). The
/// broker and the other clients never wait for it. Up to
/// [`max_queued_bytes`](super::Server::max_queued_bytes) of memory are kept,
/// 16 MiB by default, which is more than ten thousand messages of an
/// ordinary size.
///
/// When that is full, messages are dropped, and the next one that is handed
/// out says how many ([`Message::missed`]). Dropped first are those for
/// which a newer one on the same topic waits, the oldest of them first. So
/// the client learns the last state of every device, however busy other
/// topics are. Only when no such message is left, because the last ones of
/// all topics do not fit together, the oldest are dropped.
///
/// A program that follows states can catch up after something was missed by
/// subscribing again, which sends the retained messages again, and by asking
/// the devices. The retained messages of a subscription arrive all at once:
/// if they do not fit together, some are missing each time, and it takes
/// several narrower filters or a higher limit
/// ([`Server::with_max_queued_bytes`](super::Server::with_max_queued_bytes)).
///
/// # Its place
///
/// The broker knows it as `$local/<name>`. No other client can take that
/// place: a second local client with the same name is refused
/// ([`LocalClientError::NameInUse`]), and so is a CONNECT from the network
/// that names this client identifier, with Reason Code 0x85, Client
/// Identifier not valid (5.0 `[MQTT-3.1.3-8]`), or return code 0x02 (3.1.1
/// `[MQTT-3.1.3-9]`). A device that is called `hub` like a local client is a
/// client of its own.
///
/// # The end
///
/// Its session ends when it is dropped: its subscriptions are gone at once,
/// what waits for it as well, and its publishers return
/// [`LocalClientError::Closed`]. After [`close`](Self::close) and after a
/// stop of the server it can still take what waits, and then
/// [`next`](Self::next) returns `None`.
pub struct LocalClient {
    publisher: Publisher,
    mailbox: Mailbox,
}

impl LocalClient {
    /// The next message, as soon as there is one. `None` once the client is
    /// [closed](Self::close) or the server stopped, and everything that had
    /// arrived has been handed out.
    ///
    /// The future can be dropped before it is done, in a `select!` for
    /// example, and no message is lost.
    pub async fn next(&mut self) -> Option<Message> {
        self.mailbox.next().await
    }

    /// Subscribe to the topics that match `filter` (5.0 and 3.1.1 §4.7.1).
    ///
    /// When this returns, the retained messages of these topics wait for the
    /// client, in no particular order, and every message that is published
    /// from now on comes behind them. To subscribe to the same filter again
    /// changes nothing and sends the retained messages again (5.0
    /// `[MQTT-3.8.4-4]`, 3.1.1 `[MQTT-3.8.4-3]`).
    ///
    /// A message that matches several filters arrives once (5.0
    /// `[MQTT-3.3.4-2]`, 3.1.1 `[MQTT-3.3.5-1]`). The retained ones belong to
    /// the subscription: each filter that matches brings them.
    ///
    /// There is no `QoS` to choose. It is about what may happen to a message
    /// on its way over a network, and there is none here:
    /// [`Message::qos`] is the one a message was published with.
    ///
    /// # Errors
    /// [`LocalClientError::InvalidFilter`] and [`LocalClientError::Closed`].
    pub async fn subscribe(&self, filter: &str) -> Result<(), LocalClientError> {
        let subscribe = PacketV5::Subscribe(SubscribeV5 {
            packet_id: NO_PACKET_ID,
            properties: vec![],
            subscriptions: vec![SubscriptionV5 {
                topic_filter: filter.to_owned(),
                // "I would like to receive Messages matching this filter at
                // the QoS with which they were published" (5.0 §3.8.4).
                qos: QoS::ExactlyOnce,
                no_local: false,
                // RETAIN is 1 for what the broker had stored, and only then.
                retain_as_published: false,
                retain_handling: RetainHandling::SendOnSubscribe,
            }],
        });
        match self.request(subscribe).await? {
            ReasonCode::TopicFilterInvalid => Err(LocalClientError::InvalidFilter),
            // The broker has no other reason to refuse a client inside the
            // process; if it gets one, this is no success.
            refused if refused.is_error() => Err(LocalClientError::Rejected),
            _granted => Ok(()),
        }
    }

    /// End the subscription to `filter`. Returns whether there was one: a
    /// filter is the same only if it is written the same (5.0 and 3.1.1
    /// `[MQTT-3.10.4-1]`).
    ///
    /// Messages that had arrived because of it are still handed out (5.0 and
    /// 3.1.1 §3.10.4).
    ///
    /// # Errors
    /// [`LocalClientError::Closed`].
    pub async fn unsubscribe(&self, filter: &str) -> Result<bool, LocalClientError> {
        let unsubscribe = PacketV5::Unsubscribe(UnsubscribeV5 {
            packet_id: NO_PACKET_ID,
            properties: vec![],
            topic_filters: vec![filter.to_owned()],
        });
        Ok(self.request(unsubscribe).await? == ReasonCode::Success)
    }

    /// The end of the client that publishes. It can be cloned and used from
    /// other tasks.
    #[must_use]
    pub fn publisher(&self) -> Publisher {
        self.publisher.clone()
    }

    /// End the session of the client. Nothing arrives from now on, and its
    /// publishers return [`LocalClientError::Closed`];
    /// [`next`](Self::next) hands out what had arrived and then `None`.
    ///
    /// A client that is dropped needs no `close`.
    pub async fn close(&self) {
        let Publisher {
            hub, registration, ..
        } = &self.publisher;
        consume_budget().await;
        hub.enter(|state| state.disconnect(registration));
    }

    /// Bring a packet with one topic filter to the broker, and return the
    /// Reason Code of its answer.
    async fn request(&self, packet: PacketV5) -> Result<ReasonCode, LocalClientError> {
        let Publisher {
            hub, registration, ..
        } = &self.publisher;
        consume_budget().await;
        hub.enter(|state| state.request(registration, packet))
    }
}

impl Drop for LocalClient {
    fn drop(&mut self) {
        let Publisher {
            hub, registration, ..
        } = &self.publisher;
        hub.leave(registration);
    }
}

/// The packet identifier of a request inside the process. It would tell
/// which request an answer belongs to; here the answer is what the call
/// returns.
const NO_PACKET_ID: u16 = 0;

/// Publishes messages in the name of a [`LocalClient`]
/// ([`LocalClient::publisher`]). A clone is two reference counts, and every
/// clone can be used at the same time.
///
/// It does not keep its client: when that is closed or dropped, or the server
/// is stopped, it returns [`LocalClientError::Closed`].
#[derive(Clone)]
pub struct Publisher {
    hub: Arc<Hub>,
    registration: Arc<Registration>,
    /// [`Server::with_max_packet_size`](super::Server::with_max_packet_size).
    max_packet_size: usize,
    /// For how many seconds a message counts ([`Self::expiring_after`]).
    lifetime: Option<u32>,
}

impl Publisher {
    /// A publisher whose messages count for `time` only, such as an order to open
    /// a door ([`ORDER_LIFETIME`]). This one stays as it is.
    ///
    /// When the time is over, a message is not sent any more to a device that was
    /// away, or behind with others, and one that is
    /// [retained](Self::publish_retained) is not there any more for whoever comes
    /// later. A 5.0 device is told how much of the time is left (Message Expiry
    /// Interval, 5.0 §3.3.2.3.3), in whole seconds; a part of one counts as a whole
    /// one. For a 3.1.1 device the server alone sees to it.
    ///
    /// Nobody can take back what has been sent. A message at `QoS` 1 or 2 that is not
    /// acknowledged is sent again on the next connection of its session, however
    /// late that is (5.0 `[MQTT-4.3.3-7]`, `[MQTT-4.4.0-1]`). So an order that must
    /// not come late is published at `QoS` 0: it arrives once or not at all.
    #[must_use]
    pub fn expiring_after(&self, time: Duration) -> Self {
        let part = u64::from(time.subsec_nanos() > 0);
        let seconds = time.as_secs().saturating_add(part);
        Self {
            lifetime: Some(u32::try_from(seconds).unwrap_or(u32::MAX)),
            ..self.clone()
        }
    }

    /// Publish `payload` on `topic`, for the clients that are subscribed to
    /// it now.
    ///
    /// When this returns, the broker has the message and it is on its way to
    /// them, each getting it at `qos` or at the `QoS` of its subscription if
    /// that is lower. Whether there are any is in [`Accepted`]; whether it
    /// has reached them is not. Messages that are published one after the
    /// other arrive in that order (5.0 `[MQTT-4.6.0-5]`, 3.1.1
    /// `[MQTT-4.6.0-6]`).
    ///
    /// If the future is dropped before it is done, the message has not been
    /// published.
    ///
    /// # Errors
    /// [`LocalClientError::InvalidTopic`], [`LocalClientError::TooLarge`],
    /// [`LocalClientError::Rejected`] and [`LocalClientError::Closed`]. The
    /// message has gone to nobody then.
    pub async fn publish(
        &self,
        topic: &str,
        payload: impl Into<Bytes> + Send,
        qos: QoS,
    ) -> Result<Accepted, LocalClientError> {
        self.send(topic, payload.into(), qos, false).await
    }

    /// [`Self::publish`], and have the broker keep the message for the
    /// clients that subscribe to the topic later, in the place of the one it
    /// has for this topic (5.0 and 3.1.1 §3.3.1.3). An empty payload removes
    /// that one, and nothing is kept.
    ///
    /// This is for what holds until further notice, a state. A command that
    /// is kept is carried out again by a device each time it connects. A
    /// broker that is configured without retained messages
    /// ([`BrokerConfig`](crate::broker::BrokerConfig)) keeps nothing.
    ///
    /// The broker keeps only so many
    /// ([`Server::with_max_retained_messages`](super::Server::with_max_retained_messages)).
    /// When it has no room for this one, the message is published all the same,
    /// and is not there for whoever subscribes later. What is returned does not
    /// say so; the metrics and the log do. The topics that have a message
    /// already go on as before.
    ///
    /// # Errors
    /// Those of [`Self::publish`].
    pub async fn publish_retained(
        &self,
        topic: &str,
        payload: impl Into<Bytes> + Send,
        qos: QoS,
    ) -> Result<Accepted, LocalClientError> {
        self.send(topic, payload.into(), qos, true).await
    }

    /// Have the broker keep nothing on `topic` any more. Nobody hears of it: the
    /// empty message that [`Self::publish_retained`] takes for that goes to the
    /// devices as well, and one that waits there for its orders may take it for one.
    ///
    /// # Errors
    /// [`LocalClientError::Closed`].
    pub async fn forget_retained(&self, topic: &str) -> Result<(), LocalClientError> {
        consume_budget().await;
        self.hub.enter(|state| {
            if !state.is_current(&self.registration) {
                return Err(LocalClientError::Closed);
            }
            state.broker.forget_retained(topic);
            Ok(())
        })
    }

    async fn send(
        &self,
        topic: &str,
        payload: Bytes,
        qos: QoS,
        retain: bool,
    ) -> Result<Accepted, LocalClientError> {
        if packet_size(topic.len(), payload.len(), qos, self.lifetime) > self.max_packet_size {
            return Err(LocalClientError::TooLarge);
        }
        let lifetime = self.lifetime.map(Property::MessageExpiryInterval);
        let message = PublishV5 {
            topic: topic.to_owned(),
            qos,
            retain,
            dup: false,
            packet_id: None,
            properties: lifetime.into_iter().collect(),
            payload,
        };
        consume_budget().await;
        self.hub
            .enter(|state| state.publish_local(&self.registration, &message))
    }
}

/// How long the PUBLISH of a 5.0 device with this message is, with no other property
/// than the Message Expiry Interval (5.0 §3.3).
const fn packet_size(topic: usize, payload: usize, qos: QoS, lifetime: Option<u32>) -> usize {
    let packet_id = match qos {
        QoS::AtMostOnce => 0,
        QoS::AtLeastOnce | QoS::ExactlyOnce => 2,
    };
    // One byte for the identifier, four for the seconds.
    let properties = if lifetime.is_some() { 5 } else { 0 };
    // The topic name with its length, the packet identifier, the property block
    // with its length, the payload.
    let remaining = 2 + topic + packet_id + 1 + properties + payload;
    // §1.5.5: seven bits of the Remaining Length in a byte.
    let length = match remaining {
        0..=127 => 1,
        128..=16_383 => 2,
        16_384..=2_097_151 => 3,
        _ => 4,
    };
    1 + length + remaining
}

impl State {
    /// Register a client inside the process, with a mailbox as `limits` say. It
    /// may be the first one of all to publish something that is retained.
    fn connect_local(
        &mut self,
        name: &str,
        limits: Limits,
    ) -> Result<(Registration, Mailbox), LocalClientError> {
        self.broker.set_retained_limits(limits.retained);
        let client_id = self
            .broker
            .connect_local(name)
            .ok_or(LocalClientError::NameInUse)?;
        let (slot, mailbox) = mailbox(limits.max_queued_bytes);
        let registration = self.register(client_id, Destination::Mailbox(slot), KeepAlive(None));
        Ok((registration, mailbox))
    }

    /// Bring a SUBSCRIBE or an UNSUBSCRIBE with one topic filter from a
    /// client inside the process to the broker. The Reason Code of the
    /// answer is returned; the retained messages that come with a
    /// subscription go into the mailbox.
    pub(super) fn request(
        &mut self,
        registration: &Registration,
        packet: PacketV5,
    ) -> Result<ReasonCode, LocalClientError> {
        if !self.is_current(registration) {
            return Err(LocalClientError::Closed);
        }
        let actions = self.broker.handle(&registration.client_id, packet);
        let answer = actions.iter().find_map(|action| match action {
            Action::Send {
                packet:
                    PacketV5::SubAck(SubAckV5 { reason_codes, .. })
                    | PacketV5::UnsubAck(UnsubAckV5 { reason_codes, .. }),
                ..
            } => reason_codes.first().copied(),
            _ => None,
        });
        self.apply(actions);
        // The broker answers every one of these packets, with a Reason Code
        // for every topic filter (5.0 [MQTT-3.8.4-6], [MQTT-3.11.3-2]).
        answer.ok_or(LocalClientError::Rejected)
    }

    /// Bring a message from a client inside the process to the broker.
    fn publish_local(
        &mut self,
        registration: &Registration,
        message: &PublishV5,
    ) -> Result<Accepted, LocalClientError> {
        if !self.is_current(registration) {
            return Err(LocalClientError::Closed);
        }
        let (served, actions) = self
            .broker
            .publish_local(&registration.client_id, message)
            .map_err(|reason| match reason {
                ReasonCode::TopicNameInvalid => LocalClientError::InvalidTopic,
                _ => LocalClientError::Rejected,
            })?;
        self.apply(actions);
        Ok(if served == 0 {
            Accepted::NoSubscribers
        } else {
            Accepted::ForSubscribers
        })
    }
}

impl Hub {
    /// [`Server::local_client`](super::Server::local_client).
    pub(super) fn connect_local(
        self: &Arc<Self>,
        name: &str,
        limits: Limits,
    ) -> Result<LocalClient, LocalClientError> {
        let (registration, mailbox) = self.enter(|state| {
            if *self.stopping.borrow() {
                return Err(LocalClientError::Closed);
            }
            state.connect_local(name, limits)
        })?;
        Ok(LocalClient {
            publisher: Publisher {
                hub: self.clone(),
                registration: Arc::new(registration),
                max_packet_size: limits.packet_size().min(LARGEST_PACKET),
                lifetime: None,
            },
            mailbox,
        })
    }

    /// The client inside the process with this registration is being
    /// dropped: end its session.
    ///
    /// A `drop` does not wait for the lock of the state: it can happen
    /// anywhere, also in a hook of the broker, which is called under this very
    /// lock. If somebody has it, whoever takes it next ends the session before
    /// doing anything else ([`Self::enter`]), so that nobody sees a difference.
    fn leave(&self, registration: &Arc<Registration>) {
        match self.state.try_lock() {
            Ok(mut state) => state.disconnect(registration),
            Err(TryLockError::Poisoned(state)) => state.into_inner().disconnect(registration),
            Err(TryLockError::WouldBlock) => self.departed.add(registration.clone()),
        }
    }
}

/// The clients inside the process that have been dropped while somebody had
/// the lock of the state ([`Hub::leave`]).
#[derive(Default)]
pub(super) struct Departed(Mutex<Vec<Arc<Registration>>>);

impl Departed {
    fn add(&self, registration: Arc<Registration>) {
        self.list().push(registration);
    }

    /// All of them. None is left on the list.
    pub(super) fn take(&self) -> Vec<Arc<Registration>> {
        std::mem::take(&mut *self.list())
    }

    /// The list. Nothing that holds the lock can fail half-way, so a
    /// poisoned lock still guards a whole list.
    fn list(&self) -> MutexGuard<'_, Vec<Arc<Registration>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    //! What cannot be seen from outside: the lock of the state at the moment
    //! a client is dropped, and the length of a packet that is never sent.

    use super::super::Server;
    use super::{Accepted, packet_size};
    use crate::broker::auth::Authenticator;
    use crate::broker::{Broker, BrokerConfig};
    use crate::packet::QoS;
    use crate::v5::codec::encode_v5;
    use crate::v5::packet::{PacketV5, PublishV5};
    use crate::v5::property::Property;
    use bytes::Bytes;
    use futures_util::FutureExt;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_size_of_a_message_is_the_length_of_its_packet() -> TestResult {
        // Around the lengths at which the Remaining Length takes a byte more
        // (5.0 §1.5.5).
        for edge in [20, 127, 16_383, 2_097_151] {
            for payload in (edge - 17)..(edge + 4) {
                for (qos, packet_id, lifetime) in [
                    (QoS::AtMostOnce, None, None),
                    (QoS::AtMostOnce, None, Some(10)),
                    (QoS::AtLeastOnce, Some(1), None),
                    (QoS::ExactlyOnce, Some(1), Some(10)),
                ] {
                    let expiry = lifetime.map(Property::MessageExpiryInterval);
                    let packet = PacketV5::Publish(PublishV5 {
                        topic: "a/b".to_owned(),
                        qos,
                        retain: false,
                        dup: false,
                        packet_id,
                        properties: expiry.into_iter().collect(),
                        payload: Bytes::from(vec![0; payload]),
                    });
                    let on_the_wire = encode_v5(&packet)?.len();
                    let size = packet_size(3, payload, qos, lifetime);
                    assert_eq!(size, on_the_wire, "{payload}");
                }
            }
        }
        Ok(())
    }

    /// The sign-in and the topic rules are not for local clients.
    fn server() -> Server {
        Server::new(Broker::new(
            BrokerConfig::default(),
            Authenticator::default(),
        ))
    }

    #[tokio::test]
    async fn a_client_dropped_while_the_broker_is_busy_is_gone_before_the_next_thing_happens()
    -> TestResult {
        let server = server();
        let other = server.local_client("other").await?;
        let hub = server.local_client("hub").await?;
        hub.subscribe("t").await?;

        // Somebody has the lock while the client is dropped.
        server.hub.enter(|busy| {
            drop(hub);
            assert!(busy.conns.contains_key("$local/hub"));
        });
        // Nobody finds it afterwards.
        let published = other.publisher().publish("t", "1", QoS::AtMostOnce).await;
        assert_eq!(published, Ok(Accepted::NoSubscribers));
        assert!(!server.hub.state().conns.contains_key("$local/hub"));

        // The same for its name.
        let hub = server.local_client("hub").await?;
        server.hub.enter(|_| drop(hub));
        assert!(server.local_client("hub").await.is_ok());
        Ok(())
    }

    /// Another thread waits for the lock while the client is dropped, or comes a
    /// moment later: it does not find the client either way.
    #[tokio::test]
    async fn a_client_dropped_while_others_wait_for_the_broker_is_gone_before_their_turn()
    -> TestResult {
        let server = server();
        let other = server.local_client("other").await?;
        let publisher = other.publisher();
        let hub = server.local_client("hub").await?;
        hub.subscribe("t").await?;

        let waiting = server.hub.enter(|busy| {
            let waiting = std::thread::spawn(move || {
                let publish = publisher.publish("t", "1", QoS::AtMostOnce);
                publish.now_or_never()
            });
            drop(hub);
            assert!(busy.conns.contains_key("$local/hub"));
            waiting
        });
        let answer = waiting.join().map_err(|_| "the thread has panicked")?;
        assert_eq!(answer, Some(Ok(Accepted::NoSubscribers)));
        Ok(())
    }
}

//! The queue between the hub and the writer of one network connection.
//!
//! Everything the broker addresses to a client waits here until the
//! connection's writer has written it: the PUBLISH packets of its
//! subscriptions and the answers to its own packets alike. A client that
//! does not read, or reads more slowly than packets arrive for it, lets
//! the queue grow, so the queue has a limit
//! ([`Server::with_max_queued_bytes`](super::Server::with_max_queued_bytes)).
//!
//! The limit is on the memory the waiting packets take ([`memory_of`]), not
//! on their length on the wire: a PINGRESP is two bytes on the wire and a
//! few hundred in the queue. A packet stays counted until the writer comes
//! back for the next one, that is, while it is being written as well.
//!
//! Nobody waits for room. [`Outbox::send`] returns at once: the packet has
//! been taken, or it does not fit, and then the queue takes nothing more
//! and the connection is closed. The hub is never held up by a connection
//! that does not read.
//!
//! The values travel through a channel that has no capacity of its own.
//! Every packet that enters it has been admitted against the limit first,
//! under one lock with the count; the two marks that are no packets
//! ([`ConnMsg::V311`], [`ConnMsg::Close`]) enter it at most once each for a
//! connection.
//!
//! # Too late
//!
//! A message can say how long it is worth something (Message Expiry Interval, 5.0
//! §3.3.2.3.3). One at `QoS` 0 whose time is over while others stand in front of
//! it is not written any more, so that a lamp which has been slow does not hear
//! an order that nobody expects any more. A message at `QoS` 1 or 2 is under way
//! for its session as soon as it is here, and comes again on the next connection
//! if it is not acknowledged. It is written, and says how much of its time is
//! left, like every other one (`[MQTT-3.3.2-6]`).

use super::ConnMsg;
use crate::broker::expiry::{interval, set_time_left};
use crate::memory::{self, allocation, binary, properties, text};
use crate::packet::QoS;
use crate::v5::packet::{PacketV5, PublishV5, SubscriptionV5};
use crate::v5::reason::ReasonCode;
use std::mem::size_of;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

/// One value in the channel, and what it has been counted as.
struct Queued {
    message: ConnMsg,
    bytes: Bytes,
    /// When the time of a message is over that others stand in front of. What
    /// nothing stands in front of is written at once.
    expires: Option<Instant>,
}

impl Queued {
    fn of(packet: PacketV5, bytes: Bytes, has_to_wait: bool) -> Self {
        let lifetime = match &packet {
            PacketV5::Publish(message) if has_to_wait => interval(&message.properties),
            _ => None,
        };
        let lifetime = lifetime.map(|seconds| Duration::from_secs(seconds.into()));
        Self {
            message: ConnMsg::Packet(Box::new(packet)),
            bytes,
            expires: lifetime.and_then(|lifetime| Instant::now().checked_add(lifetime)),
        }
    }

    /// What is no packet.
    const fn mark(message: ConnMsg) -> Self {
        Self {
            message,
            bytes: Bytes::NONE,
            expires: None,
        }
    }

    /// What there is to be written of it now. `None` for a message at `QoS` 0 whose
    /// time is over.
    fn in_time(self) -> Option<ConnMsg> {
        let Self {
            mut message,
            expires,
            ..
        } = self;
        if let (Some(expires), ConnMsg::Packet(packet)) = (expires, &mut message) {
            if let PacketV5::Publish(message) = &mut **packet {
                let now = Instant::now();
                if message.qos == QoS::AtMostOnce && expires <= now {
                    return None;
                }
                let (expires, now) = (expires.into_std(), now.into_std());
                set_time_left(&mut message.properties, Some(expires), Some(now));
            }
        }
        Some(message)
    }
}

/// What a packet has been counted as: no more than 4 GiB, which no packet comes
/// near.
#[derive(Clone, Copy)]
struct Bytes {
    count: u32,
    /// Whether it is counted with the messages that were offered.
    is_offered: bool,
}

impl Bytes {
    /// Of what is no packet.
    const NONE: Self = Self {
        count: 0,
        is_offered: false,
    };

    fn of(packet: &PacketV5, is_offered: bool) -> Self {
        Self {
            count: u32::try_from(memory_of(packet)).unwrap_or(u32::MAX),
            is_offered,
        }
    }

    const fn count(self) -> usize {
        self.count as usize
    }
}

/// What is known of a queue besides its contents.
struct Account {
    /// The memory count of the packets that wait and of the one the writer
    /// has taken and not finished writing.
    bytes: usize,
    /// The same of the messages that were offered ([`Outbox::offer`]). They have
    /// a limit of their own, which is as high, so that they are never the reason
    /// why something else does not fit.
    offered: usize,
    /// The connection is being closed: nothing more is taken.
    closed: bool,
}

impl Account {
    /// Whether the writer has still something to write.
    const fn is_busy(&self) -> bool {
        self.bytes > 0 || self.offered > 0
    }
}

struct Shared {
    /// [`Server::with_max_queued_bytes`](super::Server::with_max_queued_bytes).
    limit: usize,
    account: Mutex<Account>,
    /// Told once, when the queue stops taking packets.
    closing: Notify,
}

impl Shared {
    /// The account. Nothing that holds the lock can fail half-way, so a
    /// poisoned lock still guards a consistent account.
    fn account(&self) -> MutexGuard<'_, Account> {
        self.account.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A packet did not fit into the queue of a connection. It has not been
/// queued, nothing more will be, and the writer closes the connection after
/// what is queued. What is left to the caller is the registry and the
/// broker.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Full;

/// The sending end of the queue to one connection's writer task.
#[derive(Clone)]
pub(super) struct Outbox {
    queue: mpsc::UnboundedSender<Queued>,
    shared: Arc<Shared>,
}

/// The receiving end of the queue: what the connection's writer task reads
/// from.
pub(super) struct Inbox {
    queue: mpsc::UnboundedReceiver<Queued>,
    shared: Arc<Shared>,
    /// The memory count of the packet the writer has taken last.
    writing: Bytes,
}

/// The queue of a new network connection, for packets that take up to
/// `limit` bytes of memory together.
pub(super) fn outbox(limit: usize) -> (Outbox, Inbox) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared {
        limit,
        account: Mutex::new(Account {
            bytes: 0,
            offered: 0,
            closed: false,
        }),
        closing: Notify::new(),
    });
    let outbox = Outbox {
        queue: sender,
        shared: shared.clone(),
    };
    let inbox = Inbox {
        queue: receiver,
        shared,
        writing: Bytes::NONE,
    };
    (outbox, inbox)
}

impl Outbox {
    /// Queue `packet` for the connection's writer, if it fits: if the
    /// packets that wait, the one that is being written and this one take
    /// no more than the limit together. A packet for which nothing has to
    /// wait is taken whatever its size, so that a packet of the maximum
    /// packet size can be delivered under any limit.
    ///
    /// Once the connection is being closed the packet is dropped; there is
    /// nothing for the caller to do then.
    ///
    /// # Errors
    /// [`Full`] when the packet does not fit. The queue has been closed as
    /// by [`Self::close`].
    pub(super) fn send(&self, packet: PacketV5) -> Result<(), Full> {
        self.queue_within(self.shared.limit, packet)
    }

    /// Queue `packet` for the connection's writer whatever the limit: it is
    /// what a client that has come back to its session is sent again (5.0
    /// §4.4). How much that is the session limits already
    /// ([`SessionLimits`](crate::limits::SessionLimits)), and a device that
    /// could not be sent it could not connect any more.
    pub(super) fn send_again(&self, packet: PacketV5) -> Result<(), Full> {
        self.queue_within(usize::MAX, packet)
    }

    /// Queue `message` for the connection's writer if it fits next to the other
    /// ones that were offered; otherwise it is left out, and nothing else
    /// happens. Returns whether it has been queued.
    ///
    /// This is for the retained messages at `QoS` 0 that a subscription brings.
    /// All of them come at once, so that they do not fit does not say that the
    /// client is slow. Their payloads are those of the broker, not copies: what
    /// they take on top of what is retained is a fraction of what they count as.
    pub(super) fn offer(&self, message: PublishV5) -> bool {
        let packet = PacketV5::Publish(message);
        let bytes = Bytes::of(&packet, true);
        let mut account = self.shared.account();
        if account.closed {
            return true;
        }
        let room = self.shared.limit.saturating_sub(account.offered);
        if account.offered > 0 && bytes.count() > room {
            return false;
        }
        let queued = Queued::of(packet, bytes, account.is_busy());
        account.offered = account.offered.saturating_add(bytes.count());
        account.closed = self.queue.send(queued).is_err();
        true
    }

    /// Queue `packet` if it fits into a queue of `limit` bytes next to what
    /// waits.
    fn queue_within(&self, limit: usize, packet: PacketV5) -> Result<(), Full> {
        let bytes = Bytes::of(&packet, false);
        let mut account = self.shared.account();
        if account.closed {
            return Ok(());
        }
        if account.bytes > 0 && bytes.count() > limit.saturating_sub(account.bytes) {
            self.close_account(&mut account);
            return Err(Full);
        }
        let queued = Queued::of(packet, bytes, account.is_busy());
        account.bytes = account.bytes.saturating_add(bytes.count());
        // The writer has ended when the channel takes nothing.
        if self.queue.send(queued).is_err() {
            account.closed = true;
        }
        drop(account);
        Ok(())
    }

    /// Tell the writer that the connection speaks MQTT 3.1.1
    /// ([`ConnMsg::V311`]).
    pub(super) fn speaks_v311(&self) {
        let account = self.shared.account();
        if !account.closed {
            let _ = self.queue.send(Queued::mark(ConnMsg::V311));
        }
    }

    /// Have the connection closed by its writer after everything that is
    /// queued ([`ConnMsg::Close`]). Nothing is queued after it. The
    /// connection's task is told ([`Self::closing`]) and gives the writer a
    /// limited time for it.
    pub(super) fn close(&self) {
        self.close_account(&mut self.shared.account());
    }

    fn close_account(&self, account: &mut Account) {
        if account.closed {
            return;
        }
        account.closed = true;
        let _ = self.queue.send(Queued::mark(ConnMsg::Close));
        self.shared.closing.notify_one();
    }

    /// Wait until the connection is to be closed: [`Self::close`] has been
    /// called or a packet did not fit. One task waits for this, the one
    /// that serves the connection.
    pub(super) async fn closing(&self) {
        self.shared.closing.notified().await;
    }
}

impl Inbox {
    /// The next value for the writer; `None` when no [`Outbox`] is left.
    /// The packet the writer took before counts as written from here on. What is
    /// [too late](self#too-late) is passed over.
    pub(super) async fn recv(&mut self) -> Option<ConnMsg> {
        loop {
            self.written();
            let queued = self.queue.recv().await?;
            self.writing = queued.bytes;
            if let Some(message) = queued.in_time() {
                return Some(message);
            }
        }
    }

    /// [`Self::recv`] without waiting.
    #[cfg(test)]
    pub(super) fn try_recv(&mut self) -> Result<ConnMsg, mpsc::error::TryRecvError> {
        loop {
            self.written();
            let queued = self.queue.try_recv()?;
            self.writing = queued.bytes;
            if let Some(message) = queued.in_time() {
                return Ok(message);
            }
        }
    }

    /// Take the packet the writer took last out of the count.
    fn written(&mut self) {
        let bytes = std::mem::replace(&mut self.writing, Bytes::NONE);
        if bytes.count == 0 {
            return;
        }
        let mut account = self.shared.account();
        let together = if bytes.is_offered {
            &mut account.offered
        } else {
            &mut account.bytes
        };
        *together = together.saturating_sub(bytes.count());
    }
}

/// The memory `packet` takes while it waits in the queue of a connection,
/// in bytes.
///
/// Counted are its place in the channel, the packet itself, which is
/// allocated on its own, and every buffer it owns: topic names, payloads,
/// the list of properties and what the properties hold, reason codes,
/// topic filters ([`memory`]). Every allocation is counted with
/// [`PER_ALLOCATION`](memory::PER_ALLOCATION) on top, which covers the share of
/// a queued value in the bookkeeping of the channel as well (about a byte).
///
/// A packet without a buffer of its own, such as a PINGRESP or an
/// acknowledgement without properties, counts as 272 bytes on a 64-bit
/// target: 40 for its place in the channel, 200 for the packet and 32 for
/// its allocation.
pub(super) fn memory_of(packet: &PacketV5) -> usize {
    let buffers = match packet {
        PacketV5::Connect(connect) => {
            text(&connect.client_id)
                + properties(&connect.properties)
                + connect.will.as_ref().map_or(0, |will| {
                    text(&will.topic) + binary(&will.payload) + properties(&will.properties)
                })
                + connect.username.as_ref().map_or(0, text)
                + connect.password.as_ref().map_or(0, binary)
        }
        PacketV5::ConnAck(ack) => properties(&ack.properties),
        PacketV5::Publish(publish) => memory::publish(publish),
        PacketV5::PubAck(ack) => properties(&ack.properties),
        PacketV5::PubRec(ack) => properties(&ack.properties),
        PacketV5::PubRel(ack) => properties(&ack.properties),
        PacketV5::PubComp(ack) => properties(&ack.properties),
        PacketV5::Subscribe(subscribe) => {
            properties(&subscribe.properties)
                + allocation(subscribe.subscriptions.capacity() * size_of::<SubscriptionV5>())
                + subscribe
                    .subscriptions
                    .iter()
                    .map(|subscription| text(&subscription.topic_filter))
                    .sum::<usize>()
        }
        PacketV5::SubAck(ack) => {
            properties(&ack.properties)
                + allocation(ack.reason_codes.capacity() * size_of::<ReasonCode>())
        }
        PacketV5::Unsubscribe(unsubscribe) => {
            properties(&unsubscribe.properties)
                + allocation(unsubscribe.topic_filters.capacity() * size_of::<String>())
                + unsubscribe.topic_filters.iter().map(text).sum::<usize>()
        }
        PacketV5::UnsubAck(ack) => {
            properties(&ack.properties)
                + allocation(ack.reason_codes.capacity() * size_of::<ReasonCode>())
        }
        PacketV5::PingReq | PacketV5::PingResp => 0,
        PacketV5::Disconnect(disconnect) => properties(&disconnect.properties),
        PacketV5::Auth(auth) => properties(&auth.properties),
    };
    size_of::<Queued>() + allocation(size_of::<PacketV5>()) + buffers
}

#[cfg(test)]
mod tests {
    //! What a packet is counted as, and what a queue takes.

    use super::{Full, Inbox, Queued, memory_of, outbox};
    use crate::memory::PER_ALLOCATION;
    use crate::packet::QoS;
    use crate::runtime::ConnMsg;
    use crate::v5::codec::encode_v5;
    use crate::v5::packet::{
        AuthV5, ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5,
        PubRelV5, PublishV5, RetainHandling, SubAckV5, SubscribeV5, SubscriptionV5, UnsubAckV5,
        UnsubscribeV5, Will,
    };
    use crate::v5::property::Property;
    use crate::v5::reason::ReasonCode;
    use bytes::Bytes;
    use futures_util::FutureExt;
    use std::mem::size_of;
    use std::time::Duration;
    use tokio::time::advance;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// 100 000 bytes for the payloads of these tests.
    static PAYLOAD: [u8; 100_000] = [0x5a; 100_000];

    /// What a packet without a buffer of its own counts as: its place in
    /// the channel and its own allocation.
    const BARE: usize = size_of::<Queued>() + size_of::<PacketV5>() + PER_ALLOCATION;

    /// What a string of `capacity` bytes adds to the count of its packet.
    const fn string(capacity: usize) -> usize {
        capacity + PER_ALLOCATION
    }

    /// What `length` bytes of payload or other binary data add.
    const fn bytes(length: usize) -> usize {
        length + 2 * PER_ALLOCATION
    }

    /// What a list with room for `capacity` properties adds, without what
    /// the properties hold.
    const fn list(capacity: usize) -> usize {
        capacity * size_of::<Property>() + PER_ALLOCATION
    }

    /// A PUBLISH at `QoS` 0 without properties.
    fn publish(topic: &str, payload: &'static [u8]) -> PublishV5 {
        PublishV5 {
            topic: topic.to_owned(),
            qos: QoS::AtMostOnce,
            retain: false,
            dup: false,
            packet_id: None,
            properties: Vec::new(),
            payload: Bytes::from_static(payload),
        }
    }

    #[test]
    fn a_packet_without_buffers_counts_as_its_place_in_the_queue_and_its_allocation() {
        assert_eq!(memory_of(&PacketV5::PingResp), BARE);
        assert_eq!(memory_of(&PacketV5::PingReq), BARE);
        let puback = PacketV5::PubAck(PubAckV5 {
            packet_id: 7,
            reason_code: ReasonCode::Success,
            properties: Vec::new(),
        });
        assert_eq!(memory_of(&puback), BARE);
        assert_eq!(memory_of(&PacketV5::Publish(publish("", b""))), BARE);
        // The number the documentation gives. A PINGRESP is two bytes on
        // the wire; that is no measure of what it takes while it waits.
        if cfg!(target_pointer_width = "64") {
            assert_eq!(BARE, 272);
        }
    }

    #[test]
    fn a_publish_counts_its_topic_its_payload_and_its_properties() {
        let topic = PacketV5::Publish(publish("state/lamp", b""));
        assert_eq!(memory_of(&topic), BARE + string(10));

        let payload = PacketV5::Publish(publish("", &PAYLOAD[..1000]));
        assert_eq!(memory_of(&payload), BARE + bytes(1000));

        let properties = vec![
            Property::PayloadFormatIndicator(1),
            Property::MessageExpiryInterval(60),
            Property::ContentType("text/plain".to_owned()),
            Property::ResponseTopic("answers".to_owned()),
            Property::CorrelationData(Bytes::from_static(b"12345")),
            Property::UserProperty("a".to_owned(), "bc".to_owned()),
            Property::SubscriptionIdentifier(3),
        ];
        let held = string(10) + string(7) + bytes(5) + string(1) + string(2);
        let expected = BARE + list(properties.capacity()) + held;
        let with_properties = PacketV5::Publish(PublishV5 {
            properties,
            ..publish("", b"")
        });
        assert_eq!(memory_of(&with_properties), expected);
    }

    #[test]
    fn strings_and_lists_count_with_their_capacity() {
        let mut topic = String::with_capacity(4096);
        topic.push('t');
        let mut properties = Vec::with_capacity(64);
        properties.push(Property::TopicAlias(1));
        let expected = BARE + string(topic.capacity()) + list(properties.capacity());
        assert!(expected >= BARE + 4096 + 64 * size_of::<Property>());
        let packet = PacketV5::Publish(PublishV5 {
            topic,
            properties,
            ..publish("", b"")
        });
        assert_eq!(memory_of(&packet), expected);
    }

    /// A list of properties with one Reason String, and what it counts as.
    fn reason() -> (Vec<Property>, usize) {
        let properties = vec![Property::ReasonString("why".to_owned())];
        (properties, list(1) + string(3))
    }

    /// A CONNECT and a CONNACK with every buffer they can own, each with
    /// what it counts as on top of [`BARE`].
    fn opening_packets() -> Vec<(PacketV5, usize)> {
        let connect = ConnectV5 {
            client_id: "lamp".to_owned(),
            clean_start: true,
            keep_alive_secs: 0,
            properties: vec![Property::AuthenticationMethod("plain".to_owned())],
            will: Some(Will {
                topic: "gone/lamp".to_owned(),
                payload: Bytes::from_static(b"lost"),
                qos: QoS::AtMostOnce,
                retain: false,
                properties: vec![Property::WillDelayInterval(5)],
            }),
            username: Some("anna".to_owned()),
            password: Some(Bytes::from_static(b"secret")),
        };
        let connect_counts =
            string(4) + list(1) + string(5) + string(9) + bytes(4) + list(1) + string(4) + bytes(6);
        let connack = ConnAckV5 {
            session_present: false,
            reason_code: ReasonCode::Success,
            properties: vec![
                Property::AssignedClientIdentifier("auto-1".to_owned()),
                Property::ResponseInformation("answers/".to_owned()),
                Property::ServerReference("other".to_owned()),
                Property::AuthenticationData(Bytes::from_static(b"12")),
                Property::MaximumPacketSize(4096),
            ],
        };
        let connack_counts = list(5) + string(6) + string(8) + string(5) + bytes(2);
        vec![
            (PacketV5::Connect(connect), connect_counts),
            (PacketV5::ConnAck(connack), connack_counts),
        ]
    }

    /// SUBSCRIBE, SUBACK, UNSUBSCRIBE and UNSUBACK with their lists.
    fn subscription_packets() -> Vec<(PacketV5, usize)> {
        let subscription = |filter: &str| SubscriptionV5 {
            topic_filter: filter.to_owned(),
            qos: QoS::AtMostOnce,
            no_local: false,
            retain_as_published: false,
            retain_handling: RetainHandling::SendOnSubscribe,
        };
        let subscribe = SubscribeV5 {
            packet_id: 1,
            properties: Vec::new(),
            subscriptions: vec![subscription("state/#"), subscription("+/lamp")],
        };
        let subscribe_counts =
            2 * size_of::<SubscriptionV5>() + PER_ALLOCATION + string(7) + string(6);
        let unsubscribe = UnsubscribeV5 {
            packet_id: 2,
            properties: Vec::new(),
            topic_filters: vec!["state/#".to_owned(), "+/lamp".to_owned()],
        };
        let unsubscribe_counts = 2 * size_of::<String>() + PER_ALLOCATION + string(7) + string(6);
        let codes = || {
            vec![
                ReasonCode::Success,
                ReasonCode::Success,
                ReasonCode::Success,
            ]
        };
        let codes_count = 3 * size_of::<ReasonCode>() + PER_ALLOCATION;
        let suback = SubAckV5 {
            packet_id: 1,
            properties: reason().0,
            reason_codes: codes(),
        };
        let unsuback = UnsubAckV5 {
            packet_id: 2,
            properties: reason().0,
            reason_codes: codes(),
        };
        vec![
            (PacketV5::Subscribe(subscribe), subscribe_counts),
            (PacketV5::SubAck(suback), reason().1 + codes_count),
            (PacketV5::Unsubscribe(unsubscribe), unsubscribe_counts),
            (PacketV5::UnsubAck(unsuback), reason().1 + codes_count),
        ]
    }

    /// The packets whose only buffers are their properties.
    fn packets_with_properties_only() -> Vec<(PacketV5, usize)> {
        let (packet_id, reason_code) = (9, ReasonCode::Success);
        let (properties, counts) = reason();
        let packets = vec![
            PacketV5::PubAck(PubAckV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            }),
            PacketV5::PubRec(PubRecV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            }),
            PacketV5::PubRel(PubRelV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            }),
            PacketV5::PubComp(PubCompV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            }),
            PacketV5::Disconnect(DisconnectV5 {
                reason_code: ReasonCode::SessionTakenOver,
                properties: properties.clone(),
            }),
            PacketV5::Auth(AuthV5 {
                reason_code,
                properties,
            }),
        ];
        packets.into_iter().map(|packet| (packet, counts)).collect()
    }

    /// One packet of every kind that owns buffers, with what it counts as
    /// on top of [`BARE`].
    fn packets_with_buffers() -> Vec<(PacketV5, usize)> {
        let mut packets = opening_packets();
        packets.extend(subscription_packets());
        packets.extend(packets_with_properties_only());
        packets
    }

    #[test]
    fn every_packet_counts_the_buffers_it_owns() {
        for (packet, buffers) in packets_with_buffers() {
            assert_eq!(memory_of(&packet), BARE + buffers, "{packet:?}");
        }
    }

    #[test]
    fn no_packet_counts_as_less_than_its_length_on_the_wire() -> TestResult {
        let mut packets: Vec<PacketV5> = packets_with_buffers()
            .into_iter()
            .map(|(packet, _)| packet)
            .collect();
        packets.push(PacketV5::PingReq);
        packets.push(PacketV5::PingResp);
        packets.push(PacketV5::Publish(publish("state/lamp", &PAYLOAD)));
        for packet in packets {
            let on_the_wire = encode_v5(&packet)?.len();
            assert!(memory_of(&packet) >= on_the_wire, "{packet:?}");
        }
        Ok(())
    }

    /// What the writer of a connection is handed.
    #[derive(Debug, PartialEq, Eq)]
    enum Handed {
        Packet(PacketV5),
        V311,
        Close,
    }

    /// Everything the writer would be handed now, in order. The writer has
    /// written all of it afterwards.
    fn handed(inbox: &mut Inbox) -> Vec<Handed> {
        let mut handed = Vec::new();
        while let Ok(message) = inbox.try_recv() {
            handed.push(match message {
                ConnMsg::Packet(packet) => Handed::Packet(*packet),
                ConnMsg::V311 => Handed::V311,
                ConnMsg::Close => Handed::Close,
            });
        }
        handed
    }

    fn pingresp() -> Handed {
        Handed::Packet(PacketV5::PingResp)
    }

    #[test]
    fn packets_are_taken_up_to_the_limit_and_the_one_that_does_not_fit_closes_the_queue() {
        // Room for three packets exactly, and one byte less than that.
        for (limit, fit) in [(3 * BARE, 3), (3 * BARE - 1, 2)] {
            let (outbox, mut inbox) = outbox(limit);
            for _ in 0..fit {
                assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
            }
            assert_eq!(outbox.send(PacketV5::PingResp), Err(Full));
            // From here on nothing is taken, and there is nothing more to
            // tell the sender.
            assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
            outbox.speaks_v311();
            outbox.close();
            // What had been taken, then the end. No packet says why.
            let mut expected: Vec<Handed> = (0..fit).map(|_| pingresp()).collect();
            expected.push(Handed::Close);
            assert_eq!(handed(&mut inbox), expected, "a limit of {limit}");
        }
    }

    #[test]
    fn a_packet_for_which_nothing_waits_is_taken_whatever_its_size() {
        let large = PacketV5::Publish(publish("state/lamp", &PAYLOAD));
        let (outbox, mut inbox) = outbox(1);
        assert_eq!(outbox.send(large.clone()), Ok(()));
        assert_eq!(handed(&mut inbox), [Handed::Packet(large.clone())]);
        // And again, now that it has been written.
        assert_eq!(outbox.send(large.clone()), Ok(()));
        // While it waits, the smallest packet is one too many.
        assert_eq!(outbox.send(PacketV5::PingResp), Err(Full));
        assert_eq!(handed(&mut inbox), [Handed::Packet(large), Handed::Close]);
    }

    #[test]
    fn a_packet_is_counted_until_the_writer_comes_back_for_the_next_one() {
        // The writer has taken the first of two packets and is writing it:
        // both still count, a third does not fit.
        let (outbox, mut inbox) = outbox(2 * BARE);
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert!(inbox.try_recv().is_ok());
        assert_eq!(outbox.send(PacketV5::PingResp), Err(Full));

        // The writer has come back for the second: the first is written,
        // and there is room for a third.
        let (outbox, mut inbox) = super::outbox(2 * BARE);
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert!(inbox.try_recv().is_ok());
        assert!(inbox.try_recv().is_ok());
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert_eq!(outbox.send(PacketV5::PingResp), Err(Full));
    }

    #[test]
    fn the_marks_are_not_counted_and_close_is_the_last_thing_handed_to_the_writer() {
        let (outbox, mut inbox) = outbox(BARE);
        outbox.speaks_v311();
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        outbox.close();
        outbox.close();
        outbox.speaks_v311();
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert_eq!(
            handed(&mut inbox),
            [Handed::V311, pingresp(), Handed::Close]
        );
    }

    #[test]
    fn the_task_of_the_connection_is_told_when_the_queue_closes() {
        // Not before, however much is queued.
        let (outbox, _inbox) = outbox(BARE);
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        outbox.speaks_v311();
        assert!(outbox.closing().now_or_never().is_none());
        // When the connection is closed by the hub.
        outbox.close();
        assert!(outbox.closing().now_or_never().is_some());

        // When a packet does not fit. A clone of the sending end is the
        // same queue.
        let (outbox, _inbox) = super::outbox(BARE);
        let held_by_the_hub = outbox.clone();
        assert_eq!(held_by_the_hub.send(PacketV5::PingResp), Ok(()));
        assert!(outbox.closing().now_or_never().is_none());
        assert_eq!(held_by_the_hub.send(PacketV5::PingResp), Err(Full));
        assert!(outbox.closing().now_or_never().is_some());
    }

    // ---- messages that are worth something for a while (5.0 §3.3.2.3.3) ---------

    /// A message that is worth something for `lifetime` seconds.
    fn message_for(lifetime: u32, qos: QoS, payload: &'static str) -> PublishV5 {
        PublishV5 {
            qos,
            packet_id: (qos != QoS::AtMostOnce).then_some(1),
            properties: vec![Property::MessageExpiryInterval(lifetime)],
            ..publish("door", payload.as_bytes())
        }
    }

    /// The payloads of the messages the writer is handed now, and how many seconds
    /// are left of each. It writes all of them.
    fn messages(inbox: &mut Inbox) -> Vec<(String, Option<u32>)> {
        let handed = handed(inbox).into_iter();
        let messages = handed.filter_map(|handed| match handed {
            Handed::Packet(PacketV5::Publish(message)) => Some(message),
            _ => None,
        });
        let left = |message: &PublishV5| match message.properties[..] {
            [Property::MessageExpiryInterval(left)] => Some(left),
            _ => None,
        };
        messages
            .map(|message| {
                let payload = String::from_utf8_lossy(&message.payload).into_owned();
                (payload, left(&message))
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_whose_time_is_over_while_it_waits_is_left_out() {
        let (outbox, mut inbox) = outbox(100 * BARE);
        let order = |lifetime, payload| message_for(lifetime, QoS::AtMostOnce, payload);
        // Something has to stand in front of them.
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert!(outbox.offer(order(2, "wet paint")));
        for message in [
            order(2, "unlock"),
            order(5, "warm"),
            publish("door", b"lock"),
        ] {
            assert_eq!(outbox.send(PacketV5::Publish(message)), Ok(()));
        }
        advance(Duration::from_millis(2500)).await;
        let expected = [("warm".to_owned(), Some(3)), ("lock".to_owned(), None)];
        assert_eq!(messages(&mut inbox), expected);
        // Nothing of it takes any room.
        let account = outbox.shared.account();
        assert_eq!((account.bytes, account.offered), (0, 0));
    }

    /// What a subscription brings stands in its way as well.
    #[tokio::test(start_paused = true)]
    async fn a_message_does_not_wait_too_long_behind_what_was_offered() {
        let (outbox, mut inbox) = outbox(100 * BARE);
        assert!(outbox.offer(publish("picture", b"")));
        let order = message_for(2, QoS::AtMostOnce, "unlock");
        assert_eq!(outbox.send(PacketV5::Publish(order)), Ok(()));
        advance(Duration::from_secs(2)).await;
        assert_eq!(messages(&mut inbox), [(String::new(), None)]);
    }

    /// It is sent at once. That it is worth nothing a moment later is no reason to
    /// leave it out now.
    #[tokio::test(start_paused = true)]
    async fn a_message_that_nothing_stands_in_front_of_is_handed_over() {
        let (outbox, mut inbox) = outbox(100 * BARE);
        for lifetime in [0, 1] {
            let now = message_for(lifetime, QoS::AtMostOnce, "now");
            assert_eq!(outbox.send(PacketV5::Publish(now)), Ok(()));
            advance(Duration::from_secs(1)).await;
            let expected = [("now".to_owned(), Some(lifetime))];
            assert_eq!(messages(&mut inbox), expected);
        }
    }

    /// At `QoS` 1 and 2 it has its packet identifier and is under way for the
    /// session, which waits for the acknowledgement.
    #[tokio::test(start_paused = true)]
    async fn a_message_that_is_under_way_says_how_much_is_left_of_it() {
        let (outbox, mut inbox) = outbox(100 * BARE);
        for qos in [QoS::AtLeastOnce, QoS::ExactlyOnce] {
            assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
            for (lifetime, payload) in [(2, "unlock"), (3600, "warm")] {
                let message = message_for(lifetime, qos, payload);
                assert_eq!(outbox.send(PacketV5::Publish(message)), Ok(()));
            }
            advance(Duration::from_secs(5)).await;
            let expected = [
                ("unlock".to_owned(), Some(0)),
                ("warm".to_owned(), Some(3595)),
            ];
            assert_eq!(messages(&mut inbox), expected);
        }
    }

    #[tokio::test]
    async fn the_writer_is_handed_what_is_queued_in_order_until_no_sender_is_left() {
        let (outbox, mut inbox) = outbox(4 * BARE);
        assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        assert_eq!(outbox.send(PacketV5::PingReq), Ok(()));
        assert!(matches!(
            inbox.recv().await,
            Some(ConnMsg::Packet(packet)) if *packet == PacketV5::PingResp
        ));
        assert!(matches!(
            inbox.recv().await,
            Some(ConnMsg::Packet(packet)) if *packet == PacketV5::PingReq
        ));
        drop(outbox);
        assert!(inbox.recv().await.is_none());
    }

    #[test]
    fn a_queue_whose_writer_has_ended_takes_nothing() {
        let (outbox, inbox) = outbox(2 * BARE);
        drop(inbox);
        // Nothing is kept, so nothing fills up either.
        for _ in 0..5 {
            assert_eq!(outbox.send(PacketV5::PingResp), Ok(()));
        }
    }
}

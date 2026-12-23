// SPDX-License-Identifier: Apache-2.0
//! What the broker keeps on disk: what is there after a restart, after a power
//! cut at any moment, with a disk that fails, and with a calendar that is set in
//! between.
//!
//! The broker decision core and the storage without sockets, and without
//! waiting: the time is handed in. The same with the listeners is in
//! `runtime_storage`.

mod card;
mod day;
mod files;
mod model;
mod power;
mod times;
mod what;

use bytes::Bytes;
use card::Card;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::kept::{Clock, Kept};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{Disk, Found, Storage};
use cave_home_mqtt::v5::packet::{
    ConnectV5, DisconnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5, PubRelV5, PublishV5,
    RetainHandling, SubscribeV5, SubscriptionV5, UnsubscribeV5, Will,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::cell::Cell;
use std::io;
use std::time::{Duration, Instant};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SECOND: Duration = Duration::from_secs(1);

/// Some day in 2024, in milliseconds since 1970.
const SOME_DAY: u64 = 1_710_000_000_000;

/// A broker, and what it is kept in.
struct Home<D: Disk + Clone + 'static = Card> {
    broker: Broker,
    storage: Storage,
    disk: D,
    clock: Clock,
    found: Found,
}

fn broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    auth.add_user("anna", b"pw");
    Broker::new(BrokerConfig::default(), auth)
}

impl Home {
    /// A home with an empty disk.
    fn new() -> TestResult<Self> {
        Self::on(Card::default())
    }
}

impl<D: Disk + Clone + 'static> Home<D> {
    fn on(disk: D) -> TestResult<Self> {
        let clock = Clock {
            now: Instant::now(),
            calendar: SOME_DAY,
        };
        Self::at(disk, clock)
    }

    fn at(disk: D, clock: Clock) -> TestResult<Self> {
        let (storage, kept, found) = Storage::open(disk.clone())?;
        let mut broker = broker();
        let actions = broker.restore(kept, &clock);
        assert_eq!(actions, [], "nobody is there who could be sent something");
        Ok(Self {
            broker,
            storage,
            disk,
            clock,
            found,
        })
    }

    /// Time passes, on both clocks.
    fn wait(&mut self, time: Duration) -> Vec<Action> {
        self.clock.now += time;
        self.clock.calendar += u64::try_from(time.as_millis()).unwrap_or(0);
        self.broker.advance(self.clock.now)
    }

    fn save(&mut self) -> io::Result<bool> {
        self.save_as(false)
    }

    fn save_as(&mut self, stopped: bool) -> io::Result<bool> {
        let clock = self.clock;
        let broker = &mut self.broker;
        let take = |clock: &Clock, anew| broker.take_changes(clock, anew);
        self.storage.save(stopped, || clock, take)
    }

    /// The power fails, and is back `later`. What had not been saved is gone.
    fn power_cut(self, later: Duration) -> TestResult<Self> {
        let Self { disk, clock, .. } = self;
        let calendar = clock.calendar + u64::try_from(later.as_millis())?;
        Self::at(
            disk,
            Clock {
                now: clock.now + later,
                calendar,
            },
        )
    }

    /// The broker is stopped as the server does it, after which it begins again.
    fn restart(mut self, connected: &[&str], later: Duration) -> TestResult<Self> {
        for client_id in connected {
            self.broker.network_disconnect(client_id);
        }
        self.save_as(true)?;
        self.power_cut(later)
    }

    /// Everything the broker knows. To be asked when all of it has been saved:
    /// the broker takes it for handed out.
    fn known(&mut self) -> Kept {
        let mut kept = Kept::default();
        let mut anew = true;
        loop {
            let changes = self.broker.take_changes(&self.clock, anew);
            anew = false;
            changes
                .list
                .into_iter()
                .for_each(|change| kept.apply(change));
            if changes.complete {
                return kept;
            }
        }
    }

    /// `client_id` connects for a session that is kept for `expiry` seconds.
    fn connect(&mut self, client_id: &str, expiry: u32) -> Vec<Action> {
        self.broker.connect(hello(client_id, expiry))
    }

    /// `client_id` publishes.
    fn publish(&mut self, client_id: &str, message: PublishV5) -> Vec<Action> {
        self.broker.handle(client_id, PacketV5::Publish(message))
    }

    /// What somebody who subscribes to `filter` now is sent, by topic.
    fn retained(&mut self, filter: &str) -> Vec<PublishV5> {
        thread_local!(static LAST: Cell<u64> = const { Cell::new(0) });
        let number = LAST.with(|last| {
            last.set(last.get() + 1);
            last.get()
        });
        let client_id = format!("panel-{number}");
        self.connect(&client_id, 0);
        let actions = self
            .broker
            .handle(&client_id, subscribe(filter, QoS::AtMostOnce));
        let mut messages = published(&actions, &client_id);
        self.broker.network_disconnect(&client_id);
        messages.sort_by(|a, b| a.topic.cmp(&b.topic));
        messages
    }
}

/// What a disk has.
fn kept_on<D: Disk + 'static>(disk: D) -> TestResult<Kept> {
    Ok(Storage::open(disk)?.1)
}

/// The CONNECT of `client_id` with Clean Start 0.
fn hello(client_id: &str, expiry: u32) -> ConnectV5 {
    ConnectV5 {
        client_id: client_id.to_owned(),
        clean_start: false,
        keep_alive_secs: 0,
        properties: vec![Property::SessionExpiryInterval(expiry)],
        will: None,
        username: None,
        password: None,
    }
}

/// `connect` with a retained Will "gone" on `topic`, held back for `delay`
/// seconds.
fn with_will(connect: ConnectV5, topic: &str, delay: u32) -> ConnectV5 {
    ConnectV5 {
        will: Some(Will {
            topic: topic.to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: QoS::AtLeastOnce,
            retain: true,
            properties: vec![Property::WillDelayInterval(delay)],
        }),
        ..connect
    }
}

fn subscribe(filter: &str, qos: QoS) -> PacketV5 {
    PacketV5::Subscribe(SubscribeV5 {
        packet_id: 1,
        properties: vec![],
        subscriptions: vec![SubscriptionV5 {
            topic_filter: filter.to_owned(),
            qos,
            no_local: false,
            retain_as_published: false,
            retain_handling: RetainHandling::SendOnSubscribe,
        }],
    })
}

fn unsubscribe(filter: &str) -> PacketV5 {
    PacketV5::Unsubscribe(UnsubscribeV5 {
        packet_id: 1,
        properties: vec![],
        topic_filters: vec![filter.to_owned()],
    })
}

/// A message at `QoS` 0 without properties.
fn message(topic: &str, payload: &str) -> PublishV5 {
    PublishV5 {
        topic: topic.to_owned(),
        qos: QoS::AtMostOnce,
        retain: false,
        dup: false,
        packet_id: None,
        properties: vec![],
        payload: Bytes::copy_from_slice(payload.as_bytes()),
    }
}

/// The same that is to be retained.
fn state(topic: &str, payload: &str) -> PublishV5 {
    PublishV5 {
        retain: true,
        ..message(topic, payload)
    }
}

/// `message` at another `QoS`, with a packet identifier.
fn at(qos: QoS, packet_id: u16, message: PublishV5) -> PublishV5 {
    PublishV5 {
        qos,
        packet_id: Some(packet_id),
        ..message
    }
}

/// `message` whose time is over after `seconds`.
fn for_seconds(seconds: u32, message: PublishV5) -> PublishV5 {
    PublishV5 {
        properties: vec![Property::MessageExpiryInterval(seconds)],
        ..message
    }
}

const fn puback(packet_id: u16) -> PacketV5 {
    PacketV5::PubAck(PubAckV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

const fn pubrec(packet_id: u16) -> PacketV5 {
    PacketV5::PubRec(PubRecV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

const fn pubrel(packet_id: u16) -> PacketV5 {
    PacketV5::PubRel(PubRelV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

const fn pubcomp(packet_id: u16) -> PacketV5 {
    PacketV5::PubComp(PubCompV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

/// A DISCONNECT that discards the Will.
const GOODBYE: PacketV5 = PacketV5::Disconnect(DisconnectV5 {
    reason_code: ReasonCode::Success,
    properties: vec![],
});

/// The packets for `client_id`.
fn sent(actions: &[Action], client_id: &str) -> Vec<PacketV5> {
    let sent = actions.iter().filter_map(|action| match action {
        Action::Send {
            client_id: receiver,
            packet,
        } if receiver == client_id => Some(packet.clone()),
        _ => None,
    });
    sent.collect()
}

/// The messages for `client_id`.
fn published(actions: &[Action], client_id: &str) -> Vec<PublishV5> {
    let sent = sent(actions, client_id).into_iter();
    let messages = sent.filter_map(|packet| match packet {
        PacketV5::Publish(message) => Some(message),
        _ => None,
    });
    messages.collect()
}

/// Session Present of the CONNACK for `client_id`.
fn session_present(actions: &[Action], client_id: &str) -> Option<bool> {
    sent(actions, client_id)
        .iter()
        .find_map(|packet| match packet {
            PacketV5::ConnAck(ack) => Some(ack.session_present),
            _ => None,
        })
}

/// Packet identifier, DUP and payload of `messages`.
fn exchanges(messages: &[PublishV5]) -> Vec<(Option<u16>, bool, &str)> {
    let messages = messages.iter();
    messages
        .map(|message| {
            let payload = std::str::from_utf8(&message.payload).unwrap_or("?");
            (message.packet_id, message.dup, payload)
        })
        .collect()
}

/// The Message Expiry Interval of a message.
fn time_left(message: &PublishV5) -> Option<u32> {
    message
        .properties
        .iter()
        .find_map(|property| match property {
            Property::MessageExpiryInterval(seconds) => Some(*seconds),
            _ => None,
        })
}

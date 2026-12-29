// SPDX-License-Identifier: Apache-2.0
//! The sessions of the broker decision core, without sockets: whose they
//! are, what is on its way in them, what they keep and when they end.
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019), "3.1.1"
//! the OASIS Standard "MQTT Version 3.1.1" (29 October 2014). The core
//! speaks 5.0 packets; a 3.1.1 client reaches it through `v311`, and what
//! differs for it is said where it matters. The same over real sockets, for
//! both versions, is in `runtime_sessions`.

mod alone;
mod ending;
mod identifiers;
mod in_flight;
mod message_expiry;
mod packet_size;
mod quota;
mod repeated;
mod resume;
mod together;
mod topic_rules;
mod waiting;
mod will_checked;
mod will_delay;

use bytes::Bytes;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::{
    ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5, PubRelV5,
    PublishV5, RetainHandling, SubscribeV5, SubscriptionV5,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::collections::VecDeque;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Anonymous clients may do everything.
fn open_auth() -> Authenticator {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    auth
}

fn broker() -> Broker {
    Broker::new(BrokerConfig::default(), open_auth())
}

/// The CONNECT of `client_id` with Clean Start 0, for a session that is kept
/// for `session_expiry` seconds when the connection has ended.
fn hello(client_id: &str, session_expiry: u32) -> ConnectV5 {
    ConnectV5 {
        client_id: client_id.to_owned(),
        clean_start: false,
        keep_alive_secs: 0,
        properties: vec![Property::SessionExpiryInterval(session_expiry)],
        will: None,
        username: None,
        password: None,
    }
}

/// `connect` with the user name `user_name` and the password "pw".
fn signed_in(user_name: &str, connect: ConnectV5) -> ConnectV5 {
    ConnectV5 {
        username: Some(user_name.to_owned()),
        password: Some(Bytes::from_static(b"pw")),
        ..connect
    }
}

/// SUBSCRIBE to `filter` with packet identifier 1.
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

/// A PUBLISH without properties.
fn message(topic: &str, qos: QoS, packet_id: Option<u16>, payload: &str) -> PublishV5 {
    PublishV5 {
        topic: topic.to_owned(),
        qos,
        retain: false,
        dup: false,
        packet_id,
        properties: vec![],
        payload: Bytes::copy_from_slice(payload.as_bytes()),
    }
}

const fn puback(packet_id: u16) -> PacketV5 {
    PacketV5::PubAck(PubAckV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

const fn pubrec(packet_id: u16, reason_code: ReasonCode) -> PacketV5 {
    PacketV5::PubRec(PubRecV5 {
        packet_id,
        reason_code,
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

const fn pubrel(packet_id: u16) -> PacketV5 {
    PacketV5::PubRel(PubRelV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

/// A DISCONNECT, with a Session Expiry Interval if there is to be one.
fn disconnect(reason_code: ReasonCode, session_expiry: Option<u32>) -> PacketV5 {
    PacketV5::Disconnect(DisconnectV5 {
        reason_code,
        properties: session_expiry
            .map(Property::SessionExpiryInterval)
            .into_iter()
            .collect(),
    })
}

/// The broker sends `packet` to the client.
fn send(client_id: &str, packet: PacketV5) -> Action {
    Action::Send {
        client_id: client_id.to_owned(),
        packet,
    }
}

/// The CONNACK that accepts the connection.
fn connack(client_id: &str, session_present: bool, properties: Vec<Property>) -> Action {
    send(
        client_id,
        PacketV5::ConnAck(ConnAckV5 {
            session_present,
            reason_code: ReasonCode::Success,
            properties,
        }),
    )
}

/// What `client_id` is sent, in short. "#3 on" is a PUBLISH with packet
/// identifier 3 and the payload "on"; with the DUP flag it is "#3 on again". A
/// PUBLISH at `QoS` 0 is its payload, "release #3" a PUBREL. Any other packet is
/// written out.
fn sent(actions: &[Action], client_id: &str) -> Vec<String> {
    let mut sent = Vec::new();
    for action in actions {
        match action {
            Action::Send {
                client_id: receiver,
                packet,
            } if receiver == client_id => sent.push(match packet {
                PacketV5::Publish(message) => {
                    let id = message.packet_id.map(|id| format!("#{id} "));
                    let payload = String::from_utf8_lossy(&message.payload);
                    let again = if message.dup { " again" } else { "" };
                    format!("{}{payload}{again}", id.unwrap_or_default())
                }
                PacketV5::PubRel(release) => format!("release #{}", release.packet_id),
                other => format!("{other:?}"),
            }),
            _ => {}
        }
    }
    sent
}

/// The client inside the process that publishes in a [`Home`].
const HUB: &str = "$local/hub";

/// A broker with the client "lamp", which is subscribed to "t", and one that
/// publishes there.
struct Home {
    broker: Broker,
}

impl Home {
    /// The lamp connects with `lamp` and subscribes at `qos`.
    fn with(lamp: ConnectV5, qos: QoS) -> Self {
        let mut broker = broker();
        broker.connect_local("hub");
        broker.connect(lamp);
        broker.handle("lamp", subscribe("t", qos));
        Self { broker }
    }

    /// Publish `message`. What the broker does then.
    fn publish_message(&mut self, message: &PublishV5) -> Vec<Action> {
        self.broker
            .publish_local(HUB, message)
            .map_or_else(|_| vec![], |(_, actions)| actions)
    }

    /// Publish `payload` on "t". What the broker does then.
    fn publish(&mut self, qos: QoS, payload: &str) -> Vec<Action> {
        self.publish_message(&message("t", qos, None, payload))
    }

    /// Publish `payload` on "t". What the lamp is sent then.
    fn say(&mut self, qos: QoS, payload: &str) -> Vec<String> {
        sent(&self.publish(qos, payload), "lamp")
    }

    /// The lamp sends `packet`. What it is sent then.
    fn answer(&mut self, packet: PacketV5) -> Vec<String> {
        sent(&self.broker.handle("lamp", packet), "lamp")
    }

    /// The lamp is sent `actions`, sends PUBACK for every message, and is sent
    /// more, until nothing comes any more. The messages, in order.
    fn read(&mut self, actions: Vec<Action>) -> Vec<PublishV5> {
        let mut coming = VecDeque::from(actions);
        let mut read = Vec::new();
        while let Some(action) = coming.pop_front() {
            match action {
                Action::Send {
                    client_id,
                    packet: PacketV5::Publish(message),
                } if client_id == "lamp" => {
                    if let Some(id) = message.packet_id {
                        coming.extend(self.broker.handle("lamp", puback(id)));
                    }
                    read.push(message);
                }
                _ => {}
            }
        }
        read
    }
}

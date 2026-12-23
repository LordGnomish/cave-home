// SPDX-License-Identifier: Apache-2.0
//! The sessions of the broker decision core, without sockets: whose they
//! are, what is on its way in them, what they keep and when they end.
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019), "3.1.1"
//! the OASIS Standard "MQTT Version 3.1.1" (29 October 2014). The core
//! speaks 5.0 packets; a 3.1.1 client reaches it through `v311`, and what
//! differs for it is said where it matters. The same over real sockets, for
//! both versions, is in `runtime_sessions`.

mod identifiers;
mod repeated;

use bytes::Bytes;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::{
    ConnAckV5, ConnectV5, PacketV5, PublishV5, RetainHandling, SubscribeV5, SubscriptionV5,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;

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

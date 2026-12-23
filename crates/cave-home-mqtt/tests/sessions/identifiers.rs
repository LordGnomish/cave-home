// SPDX-License-Identifier: Apache-2.0
//! The client identifier the broker gives a client that has none.
//!
//! 5.0 §3.1.3.1: the server "MUST treat this as a special case and assign a
//! unique `ClientID` to that Client" (`[MQTT-3.1.3-6]`, in 3.1.1 as well), and
//! it "MUST be a new Client Identifier not used by any other Session
//! currently in the Server" (§3.2.2.3.7 `[MQTT-3.2.2-16]`). The broker calls
//! these clients `auto-1`, `auto-2` and so on, and a device may have chosen
//! one of these names for itself.

use super::{broker, connack, hello, message, send, subscribe};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::PacketV5;
use cave_home_mqtt::v5::property::Property;

/// The CONNACK of a client that has been given `client_id`.
fn assigned(client_id: &str) -> cave_home_mqtt::broker::Action {
    let property = Property::AssignedClientIdentifier(client_id.to_owned());
    connack(client_id, false, vec![property])
}

#[test]
fn an_assigned_identifier_is_not_the_one_of_a_connected_client() {
    let mut broker = broker();
    // The first two names are taken, by clients that chose them.
    for client_id in ["auto-1", "auto-2"] {
        broker.connect(hello(client_id, 0));
        broker.handle(client_id, subscribe("t", QoS::AtMostOnce));
    }
    // Nobody is taken over: there is no Drop in front of the CONNACK.
    assert_eq!(broker.connect(hello("", 0)), [assigned("auto-3")]);
    assert_eq!(broker.session_count(), 3);

    // The two are served as before, the new client has not subscribed.
    let published = message("t", QoS::AtMostOnce, None, "1");
    let mut routed = broker.handle("auto-3", PacketV5::Publish(published.clone()));
    routed.sort_by_key(|action| format!("{action:?}"));
    assert_eq!(
        routed,
        ["auto-1", "auto-2"].map(|client_id| send(client_id, PacketV5::Publish(published.clone())))
    );
}

#[test]
fn an_assigned_identifier_is_not_the_one_of_a_stored_session() {
    let mut broker = broker();
    broker.connect(hello("auto-1", 3600));
    broker.handle("auto-1", subscribe("t", QoS::AtLeastOnce));
    broker.network_disconnect("auto-1");

    // Clean Start 0 does not make it the session of a client without a name.
    assert_eq!(broker.connect(hello("", 0)), [assigned("auto-2")]);
    let waits = message("t", QoS::AtLeastOnce, Some(5), "1");
    broker.handle("auto-2", PacketV5::Publish(waits));

    // The client it belongs to finds it as it was, and the message in it.
    assert_eq!(
        broker.connect(hello("auto-1", 3600)),
        [
            connack("auto-1", true, vec![]),
            send(
                "auto-1",
                PacketV5::Publish(message("t", QoS::AtLeastOnce, Some(1), "1"))
            )
        ]
    );
}

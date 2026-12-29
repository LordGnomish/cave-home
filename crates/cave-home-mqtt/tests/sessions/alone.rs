// SPDX-License-Identifier: Apache-2.0
//! A user who shares its password with nobody ([`Rights::is_alone`]).
//!
//! A client identifier is no secret, and the standard gives a session to whoever names
//! it (5.0 §3.1.4 `[MQTT-3.1.4-3]`). So each of these users has identifiers of its own.

use super::{HUB, connack, hello, message, open_auth, send, sent, signed_in, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::auth::Rights;
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS::AtMostOnce;
use cave_home_mqtt::v5::packet::{ConnAckV5, ConnectV5, PacketV5, PublishV5, Will};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// "anna" is alone, and "anna/set" is hers from the first time on that she signs in.
/// So is "bert", who has been there for long. Nobody says "no".
#[derive(Default)]
struct Anna {
    is_here: AtomicBool,
    begins: AtomicBool,
}

impl Rights for Anna {
    fn signs_in(&self, username: &str, _: &[u8]) -> Option<bool> {
        if username == "anna" && !self.is_here.swap(true, Ordering::Relaxed) {
            self.begins.store(true, Ordering::Relaxed);
        }
        Some(true)
    }

    fn may_say(&self, username: Option<&str>, topic: &str, payload: &[u8]) -> Option<bool> {
        let whose = match topic {
            _ if payload == b"no" => return Some(false),
            "anna/set" if self.is_here.load(Ordering::Relaxed) => "anna",
            "bert/state" => "bert",
            _ => return None,
        };
        Some(username == Some(whose))
    }

    fn may_hear(&self, username: Option<&str>, topic: &str) -> Option<bool> {
        (username == Some("anna")).then(|| topic != "bert/state")
    }

    fn is_alone(&self, username: &str) -> bool {
        ["anna", "bert"].contains(&username)
    }

    fn begins(&self, username: &str) -> bool {
        username == "anna" && self.begins.swap(false, Ordering::Relaxed)
    }
}

/// What the client "door" of "anna" is called in the broker.
const HERS: &str = "$local/\"anna\"/door";

fn broker() -> Broker {
    let mut auth = open_auth();
    auth.ask(Arc::new(Anna::default()));
    Broker::new(BrokerConfig::default(), auth)
}

/// Until now she has shared a password. Nothing waits for somebody who does not come back
/// like that.
#[test]
fn her_connection_and_her_session_from_before_end_with_the_first_one_of_her_own() {
    for is_connected in [true, false] {
        let mut broker = broker();
        let door = |name: &str| signed_in(name, hello("door", 3600));
        broker.connect(door("guest"));
        if !is_connected {
            broker.network_disconnect("door");
        }
        let mut told = broker.connect(door("anna"));
        assert_eq!(told.pop(), Some(connack(HERS, false, vec![])));
        let old = Action::Drop {
            client_id: "door".to_owned(),
            reason: ReasonCode::SessionTakenOver,
        };
        assert_eq!(told, [old][..usize::from(is_connected)]);
        assert_eq!(broker.session_count(), 1);
    }
}

/// The connection from before has not been closed yet, and she is called something else
/// now. What says that the old one is gone is still heard, once.
#[test]
fn the_will_of_her_connection_from_before_is_published() {
    let mut broker = broker();
    broker.connect(signed_in("guest", hello("watcher", 0)));
    broker.handle("watcher", subscribe("lamp/there", AtMostOnce));
    let will = Will {
        topic: "lamp/there".to_owned(),
        payload: Bytes::from_static(b"Offline"),
        qos: AtMostOnce,
        retain: false,
        properties: vec![],
    };
    broker.connect(ConnectV5 {
        will: Some(will),
        ..signed_in("guest", hello("door", 0))
    });
    let told = broker.connect(signed_in("anna", hello("door", 0)));
    assert_eq!(sent(&told, "watcher"), ["Offline"]);
    let told = broker.network_disconnect("door");
    assert_eq!(sent(&told, "watcher"), [""; 0]);
}

#[test]
fn whoever_names_her_client_identifier_is_somebody_else() {
    let mut broker = broker();
    broker.connect_local("hub");
    broker.connect(signed_in("anna", hello("first", 0)));
    broker.network_disconnect("$local/\"anna\"/first");
    let door = |name: &str| signed_in(name, hello("door", 3600));
    for (name, client_id) in [("guest", "door"), ("anna", HERS)] {
        // Nobody has to go for that, and nobody goes on with the session of the other.
        let told = broker.connect(door(name));
        assert_eq!(told, [connack(client_id, false, vec![])]);
    }
    broker.network_disconnect(HERS);
    let connected: Vec<_> = broker.connected().collect();
    assert_eq!(connected, [("door", Some("guest"))]);
    assert_eq!(broker.connect(door("guest")).len(), 2, "instead of itself");
    assert_eq!(broker.connect(door("anna")), [connack(HERS, true, vec![])]);
    // What she is called here is not for the network either.
    let reason_code = ReasonCode::ClientIdentifierNotValid;
    let refused = ConnAckV5 {
        session_present: false,
        reason_code,
        properties: vec![],
    };
    let drop = Action::Drop {
        client_id: HERS.to_owned(),
        reason: reason_code,
    };
    let told = broker.connect(signed_in("guest", hello(HERS, 0)));
    assert_eq!(told, [send(HERS, PacketV5::ConnAck(refused)), drop]);
}

/// One that is given out to her is told as it is, and is hers as well (§3.2.2.3.7).
#[test]
fn a_client_identifier_that_she_is_given_is_hers() {
    let mut broker = broker();
    let given = vec![Property::AssignedClientIdentifier("auto-1".to_owned())];
    let told = broker.connect(signed_in("anna", hello("", 3600)));
    let hers = "$local/\"anna\"/auto-1";
    assert_eq!(told, [connack(hers, false, given)]);
    let guest = signed_in("guest", hello("auto-1", 0));
    assert_eq!(broker.connect(guest), [connack("auto-1", false, vec![])]);
    broker.network_disconnect(hers);
    let goes_on = broker.connect(signed_in("anna", hello("auto-1", 3600)));
    assert_eq!(goes_on, [connack(hers, true, vec![])]);
}

/// Somebody has connected while they still were allowed to say that, and goes later.
#[test]
fn a_will_from_before_is_not_said_in_the_name_of_somebody_who_is_alone() {
    let mut broker = broker();
    for (client_id, topic) in [("first", "anna/set"), ("second", "status")] {
        let will = Will {
            topic: topic.to_owned(),
            payload: Bytes::from_static(b"open"),
            qos: AtMostOnce,
            retain: false,
            properties: vec![],
        };
        broker.connect(ConnectV5 {
            will: Some(will),
            ..signed_in("guest", hello(client_id, 0))
        });
    }
    broker.connect(signed_in("anna", hello("door", 0)));
    for filter in ["anna/set", "status"] {
        broker.handle(HERS, subscribe(filter, AtMostOnce));
    }
    let heard = ["first", "second"].map(|gone| sent(&broker.network_disconnect(gone), HERS));
    assert_eq!(heard, [vec![], vec!["open".to_owned()]]);
}

/// She would be told that each time she connects. What the home leaves there later is
/// for her.
#[test]
fn what_others_have_left_before_is_not_told_to_somebody_who_is_alone() -> Result<(), ReasonCode> {
    let mut broker = broker();
    broker.connect_local("hub");
    broker.connect(signed_in("guest", hello("guest", 0)));
    broker.connect(signed_in("bert", hello("", 0)));
    let left = |topic: &str, payload: &str| PublishV5 {
        retain: true,
        ..message(topic, AtMostOnce, None, payload)
    };
    for topic in ["anna/set", "status"] {
        broker.handle("guest", PacketV5::Publish(left(topic, "open")));
    }
    let bert = "$local/\"bert\"/auto-1";
    broker.handle(bert, PacketV5::Publish(left("bert/state", "open")));
    for hers in [vec![], vec!["close".to_owned()]] {
        broker.connect(signed_in("anna", hello("door", 0)));
        let mut told = |topic| {
            let told = broker.handle(HERS, subscribe(topic, AtMostOnce));
            // The first one is SUBACK.
            sent(&told, HERS).split_off(1)
        };
        assert_eq!(told("anna/set"), hers);
        assert_eq!(told("status"), ["open"]);
        broker.publish_local(HUB, &left("anna/set", "close"))?;
    }
    let told = broker.handle("guest", subscribe("bert/state", AtMostOnce));
    assert_eq!(sent(&told, "guest").split_off(1), ["open"]);
    Ok(())
}

/// What somebody may say can depend on what it is.
#[test]
fn a_message_is_asked_about_with_what_it_says() {
    let mut broker = broker();
    broker.connect(signed_in("guest", hello("guest", 0)));
    broker.handle("guest", subscribe("status", AtMostOnce));
    for (payload, is_heard) in [("yes", true), ("no", false)] {
        let says = PacketV5::Publish(message("status", AtMostOnce, None, payload));
        let heard = sent(&broker.handle("guest", says), "guest");
        assert_eq!(heard.contains(&payload.to_owned()), is_heard, "{heard:?}");
        let will = Will {
            topic: "status".to_owned(),
            payload: Bytes::from_static(payload.as_bytes()),
            qos: AtMostOnce,
            retain: false,
            properties: vec![],
        };
        let hello = ConnectV5 {
            will: Some(will),
            ..signed_in("guest", hello("lamp", 0))
        };
        broker.connect(hello);
        assert_eq!(broker.connected().count(), 1 + usize::from(is_heard));
        broker.network_disconnect("lamp");
    }
}

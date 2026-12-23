// SPDX-License-Identifier: Apache-2.0
//! The Will of a CONNECT is a message like any other, and is checked like one:
//! when it is given to the broker, and not when it is published. Then its client
//! is gone and cannot be told any more.
//!
//! The Will Topic is a Topic Name (5.0 §3.1.3.3). It has at least one character
//! and no wildcard (§4.7.1 `[MQTT-4.7.0-1]`, §4.7.3 `[MQTT-4.7.3-1]`,
//! `[MQTT-4.7.3-2]`), or no client could be sent the message. And who may not
//! publish on a topic may not leave a Will there. Such a CONNECT is refused with
//! the Reason Code a PUBLISH would be answered with: 0x90, Topic Name invalid, or
//! 0x87, Not authorized (§3.2.2.2). A 3.1.1 client whose Will Topic is no Topic
//! Name has no answer (3.1.1 `[MQTT-3.1.4-1]`); that is tested with `v311`.

use super::{HUB, broker, connack, hello, message, open_auth, send, sent, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::auth::{AclAction, Authenticator};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS::AtLeastOnce;
use cave_home_mqtt::v5::packet::{ConnAckV5, ConnectV5, PacketV5, Will};
use cave_home_mqtt::v5::reason::ReasonCode;

/// The CONNECT of "lamp" with the Will "gone" on `topic`, which is to be
/// retained.
fn with_will(topic: &str) -> ConnectV5 {
    ConnectV5 {
        will: Some(Will {
            topic: topic.to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: true,
            properties: vec![],
        }),
        ..hello("lamp", 0)
    }
}

/// The CONNACK that refuses the connection, and its end.
fn refused(reason_code: ReasonCode) -> [Action; 2] {
    let connack = ConnAckV5 {
        session_present: false,
        reason_code,
        properties: vec![],
    };
    [
        send("lamp", PacketV5::ConnAck(connack)),
        Action::Drop {
            client_id: "lamp".to_owned(),
            reason: reason_code,
        },
    ]
}

#[test]
fn a_will_topic_that_is_no_topic_name_is_refused() {
    let too_long = "x".repeat(65_536);
    for topic in ["", "tele/+/LWT", "tele/#", "+", "#", "a\0b", &too_long] {
        let mut broker = broker();
        broker.connect(hello("panel", 0));
        broker.handle("panel", subscribe("#", AtLeastOnce));
        assert_eq!(
            broker.connect(with_will(topic)),
            refused(ReasonCode::TopicNameInvalid),
            "{topic:.20}"
        );
        // Nobody has connected, so nobody is gone.
        assert_eq!(broker.network_disconnect("lamp"), []);
        assert_eq!(broker.session_count(), 1);
        assert_eq!(broker.retained_count(), 0);
    }
}

#[test]
fn every_topic_name_can_be_a_will_topic() {
    let longest = "x".repeat(65_535);
    for topic in ["tele/lamp/LWT", "a", "/", " ", "a//b", "$home/x", &longest] {
        let mut broker = broker();
        assert_eq!(
            broker.connect(with_will(topic)),
            [connack("lamp", false, vec![])],
            "{topic:.20}"
        );
        broker.network_disconnect("lamp");
        assert_eq!(broker.retained_count(), 1, "{topic:.20}");
    }
}

/// The client that is connected keeps its connection, its session and its own
/// Will: it is taken over only by a CONNECT that is accepted (5.0 §3.1.4).
#[test]
fn a_connected_client_does_not_notice_a_connect_that_is_refused() {
    let mut broker = broker();
    broker.connect(hello("panel", 0));
    broker.handle("panel", subscribe("status", AtLeastOnce));
    broker.connect(with_will("status"));
    assert_eq!(
        broker.connect(with_will("status/#")),
        refused(ReasonCode::TopicNameInvalid)
    );
    let lost = broker.network_disconnect("lamp");
    assert_eq!(sent(&lost, "panel"), ["#1 gone"]);
}

/// "anna" may publish below "home/anna", and nowhere else.
fn broker_with_rules() -> Broker {
    let mut auth = Authenticator::default();
    auth.add_user("anna", b"pw");
    auth.set_default_allow(false);
    auth.allow("anna", AclAction::Publish, "home/anna/#");
    Broker::new(BrokerConfig::default(), auth)
}

fn anna(connect: ConnectV5) -> ConnectV5 {
    ConnectV5 {
        username: Some("anna".to_owned()),
        password: Some(Bytes::from_static(b"pw")),
        ..connect
    }
}

#[test]
fn a_will_where_the_client_may_not_publish_is_refused() {
    let mut broker = broker_with_rules();
    assert_eq!(
        broker.connect(anna(with_will("home/door"))),
        refused(ReasonCode::NotAuthorized)
    );
    assert_eq!(broker.session_count(), 0);
    assert_eq!(
        broker.connect(anna(with_will("home/anna/status"))),
        [connack("lamp", false, vec![])]
    );
    broker.network_disconnect("lamp");
    assert_eq!(broker.retained_count(), 1);
}

/// Who cannot sign in is told that and nothing about topics.
#[test]
fn the_sign_in_is_looked_at_first() {
    let mut broker = broker_with_rules();
    for topic in ["home/door", "home/#", "home/anna/status"] {
        assert_eq!(
            broker.connect(with_will(topic)),
            refused(ReasonCode::BadUserNameOrPassword),
            "{topic}"
        );
    }
}

/// A rule about subscribing says nothing about a Will.
#[test]
fn only_the_rules_about_publishing_are_asked() {
    let mut auth = open_auth();
    auth.add_user("anna", b"pw");
    auth.deny("anna", AclAction::Subscribe, "#");
    let mut broker = Broker::new(BrokerConfig::default(), auth);
    broker.connect_local("hub");
    assert_eq!(
        broker.connect(anna(with_will("home/door"))),
        [connack("lamp", false, vec![])]
    );
    // It is there afterwards like any other client.
    let message = message("t", AtLeastOnce, None, "x");
    assert!(broker.publish_local(HUB, &message).is_ok());
}

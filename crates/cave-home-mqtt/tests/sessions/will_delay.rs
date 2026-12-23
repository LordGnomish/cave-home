// SPDX-License-Identifier: Apache-2.0
//! When the Will of a client that has left is published.
//!
//! 5.0 §3.1.3.2.2: "The Server delays publishing the Client's Will Message
//! until the Will Delay Interval has passed or the Session ends, whichever
//! happens first. If a new Network Connection to this Session is made before
//! the Will Delay Interval has passed, the Server MUST NOT send the Will
//! Message `[MQTT-3.1.3-9]`." So a lamp that loses its connection for a moment
//! is not reported as gone. A 3.1.1 Will has no delay.
//!
//! What becomes of the Will when the connection is taken over is in
//! `broker_flow.rs`.

use super::{HUB, broker, connack, disconnect, hello, message, puback, sent, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::{Action, Broker};
use cave_home_mqtt::limits::SessionLimits;
use cave_home_mqtt::packet::QoS::AtLeastOnce;
use cave_home_mqtt::v5::packet::{ConnectV5, PacketV5, PublishV5, Will};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::time::Instant;

/// The CONNECT of `client_id`. Its session is kept for `session_expiry`
/// seconds. Its Will is `payload` on "status", with a delay of `delay` seconds.
fn with_will(client_id: &str, session_expiry: u32, payload: &str, delay: u32) -> ConnectV5 {
    ConnectV5 {
        will: Some(Will {
            topic: "status".to_owned(),
            payload: Bytes::copy_from_slice(payload.as_bytes()),
            qos: AtLeastOnce,
            retain: false,
            properties: vec![Property::WillDelayInterval(delay)],
        }),
        ..hello(client_id, session_expiry)
    }
}

/// A broker that knows the time, a client "panel" that is subscribed to
/// "status", and "lamp", whose Will is "gone" there.
fn home(session_expiry: u32, delay: u32) -> Broker {
    let mut broker = broker();
    broker.advance(Instant::now());
    broker.connect(hello("panel", 0));
    broker.handle("panel", subscribe("status", AtLeastOnce));
    broker.connect(with_will("lamp", session_expiry, "gone", delay));
    broker
}

const NOTHING: [&str; 0] = [];

/// What the panel is sent among `actions`.
fn on_panel(actions: &[Action]) -> Vec<String> {
    sent(actions, "panel")
}

#[test]
fn a_client_that_comes_back_in_time_was_never_gone() {
    let mut broker = home(3600, 30);
    assert_eq!(broker.network_disconnect("lamp"), []);
    // It is back, with another Will.
    assert_eq!(
        broker.connect(with_will("lamp", 3600, "gone again", 0)),
        [connack("lamp", true, vec![])]
    );
    // The first one is not published any more, the second one is.
    let lost = broker.network_disconnect("lamp");
    assert_eq!(on_panel(&lost), ["#1 gone again"]);
    // Nor does it come back without one.
    broker.connect(with_will("lamp", 3600, "gone", 30));
    broker.network_disconnect("lamp");
    assert_eq!(
        broker.connect(hello("lamp", 3600)),
        [connack("lamp", true, vec![])]
    );
    assert_eq!(broker.network_disconnect("lamp"), []);
}

/// 5.0 §3.1.2.5: "or the Session ends".
#[test]
fn a_new_session_ends_the_wait_for_the_old_one() {
    let mut broker = home(3600, 30);
    assert_eq!(broker.network_disconnect("lamp"), []);
    let anew = broker.connect(ConnectV5 {
        clean_start: true,
        ..hello("lamp", 3600)
    });
    assert_eq!(anew[0], connack("lamp", false, vec![]));
    assert_eq!(on_panel(&anew), ["#1 gone"]);
    assert_eq!(broker.network_disconnect("lamp"), []);
}

/// A session that ends together with the connection has nothing to wait for.
#[test]
fn without_a_session_there_is_no_delay() {
    let mut broker = home(0, 30);
    let lost = broker.network_disconnect("lamp");
    assert_eq!(on_panel(&lost), ["#1 gone"]);
}

/// Too many sessions are stored, and the one that ends had its Will held back.
#[test]
fn a_session_that_has_to_go_leaves_its_will() {
    let mut broker = home(3600, 30);
    broker.set_session_limits(SessionLimits {
        max_stored_sessions: 1,
        ..SessionLimits::DEFAULT
    });
    broker.connect(with_will("plug", 3600, "plug gone", 30));
    broker.connect(hello("radio", 3600));
    assert_eq!(broker.network_disconnect("lamp"), []);
    let lost = broker.network_disconnect("plug");
    assert_eq!(on_panel(&lost), ["#1 gone"]);
    // With a DISCONNECT as well.
    let goodbye = broker.handle("radio", disconnect(ReasonCode::Success, None));
    assert_eq!(on_panel(&goodbye), ["#2 plug gone"]);
    assert_eq!(broker.network_disconnect("radio"), []);
}

/// The client sends DISCONNECT with its Will and is back before the broker has
/// heard that the old connection is closed. Its session had ended with the
/// DISCONNECT, or continues; the Will is published unless it is to be delayed.
#[test]
fn a_client_that_is_back_at_once_is_treated_like_one_that_takes_over() {
    for (session_expiry, delay, published) in [
        (0, 0, vec!["#1 gone"]),
        (0, 30, vec!["#1 gone"]),
        (3600, 0, vec!["#1 gone"]),
        (3600, 30, vec![]),
    ] {
        let mut broker = home(session_expiry, delay);
        let goodbye = disconnect(ReasonCode::DisconnectWithWill, None);
        assert_eq!(broker.handle("lamp", goodbye), []);
        let back = broker.connect(hello("lamp", 3600));
        assert_eq!(back[0], connack("lamp", session_expiry > 0, vec![]));
        assert_eq!(on_panel(&back), published, "{session_expiry}, {delay}");
        // Once.
        let lost = broker.network_disconnect("lamp");
        assert_eq!(on_panel(&lost), NOTHING, "{session_expiry}, {delay}");
    }
}

/// 5.0 §3.1.3.2 and Table 2-4: the Will Delay Interval says when the Will is to
/// be published. It is not a property of the message, unlike the others.
#[test]
fn the_message_does_not_have_the_delay() {
    for retain in [false, true] {
        let mut broker = home(0, 0);
        let others = vec![
            Property::ContentType("text/plain".to_owned()),
            Property::UserProperty("room".to_owned(), "hall".to_owned()),
        ];
        let mut properties = others.clone();
        properties.insert(1, Property::WillDelayInterval(5));
        broker.connect(ConnectV5 {
            will: Some(Will {
                topic: "status".to_owned(),
                payload: Bytes::from_static(b"gone"),
                qos: AtLeastOnce,
                retain,
                properties,
            }),
            ..hello("plug", 0)
        });
        let message = |packet_id, retain| {
            let message = PublishV5 {
                retain,
                properties: others.clone(),
                ..message("status", AtLeastOnce, Some(packet_id), "gone")
            };
            super::send("panel", PacketV5::Publish(message))
        };
        assert_eq!(broker.network_disconnect("plug"), [message(1, false)]);
        // The stored one does not have it either.
        broker.handle("panel", puback(1));
        let subscribed = broker.handle("panel", subscribe("status", AtLeastOnce));
        let stored: Vec<Action> = retain.then(|| message(2, true)).into_iter().collect();
        assert_eq!(subscribed[1..], stored);
    }
}

/// A DISCONNECT with Reason Code 0x00 deletes the Will, delay or not (5.0
/// §3.14.4 `[MQTT-3.14.4-3]`).
#[test]
fn a_client_that_says_goodbye_leaves_no_will() {
    let mut broker = home(3600, 30);
    broker.connect_local("hub");
    broker.handle("lamp", disconnect(ReasonCode::Success, None));
    assert_eq!(broker.network_disconnect("lamp"), []);
    let anew = broker.connect(ConnectV5 {
        clean_start: true,
        ..hello("lamp", 0)
    });
    assert_eq!(anew, [connack("lamp", false, vec![])]);
    // The panel is there and has missed nothing.
    let message = message("status", AtLeastOnce, None, "on");
    let published = broker.publish_local(HUB, &message);
    assert!(published.is_ok_and(|(_, actions)| on_panel(&actions) == ["#1 on"]));
}

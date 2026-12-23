// SPDX-License-Identifier: Apache-2.0
//! When a session ends.
//!
//! 5.0 §4.1: "The session can continue across a sequence of Network
//! Connections. It lasts as long as the latest Network Connection plus the
//! Session Expiry Interval." The client names the interval in its CONNECT
//! (§3.1.2.11.2) and can change it in its DISCONNECT (§3.14.2.2.2). A session
//! can also end earlier: "Stored Session State can be discarded as a result of
//! an administrator action, including an automated response to defined
//! conditions" (§4.1.1). The condition here is that there are too many: 1000
//! sessions are stored for clients that are away, unless it is set otherwise.
//!
//! 3.1.1 has no interval. A session with Clean Session 0 is stored until its
//! client begins a new one (3.1.1 §3.1.2.4), or until there are too many.

use super::{HUB, broker, connack, disconnect, hello, message, puback, sent, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::{Action, Broker};
use cave_home_mqtt::packet::QoS::AtLeastOnce;
use cave_home_mqtt::v5::packet::{ConnectV5, Will};
use cave_home_mqtt::v5::reason::ReasonCode;
use std::ops::Range;

/// So many sessions are stored for clients that are away.
const LIMIT: u32 = 1000;

/// "lamp" connects, with a session of its own that is subscribed to "t". Its
/// Will is "gone" on "status", which "watcher" is subscribed to.
fn home(session_expiry: u32) -> Broker {
    let mut broker = broker();
    broker.connect_local("hub");
    broker.connect(hello("watcher", 0));
    broker.handle("watcher", subscribe("status", AtLeastOnce));
    broker.connect(ConnectV5 {
        will: Some(Will {
            topic: "status".to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: false,
            properties: vec![],
        }),
        ..hello("lamp", session_expiry)
    });
    broker.handle("lamp", subscribe("t", AtLeastOnce));
    broker
}

/// How many sessions have a subscription for a message on "t".
fn subscribers(broker: &mut Broker) -> Option<usize> {
    let message = message("t", AtLeastOnce, None, "x");
    broker
        .publish_local(HUB, &message)
        .ok()
        .map(|(subscribers, _)| subscribers)
}

/// Whether the CONNACK for `client_id` says that its session was there.
fn returns_to_its_session(broker: &mut Broker, client_id: &str) -> bool {
    broker
        .connect(hello(client_id, 3600))
        .contains(&connack(client_id, true, vec![]))
}

// ---- DISCONNECT ----------------------------------------------------------------------------

/// 5.0 §3.1.2.11.2, non-normative: "When a Client has determined that it has no
/// further use for the Session it should disconnect with a Session Expiry
/// Interval set to 0."
#[test]
fn a_client_can_end_its_session_with_its_disconnect() {
    let mut broker = home(3600);
    let goodbye = disconnect(ReasonCode::Success, Some(0));
    assert_eq!(broker.handle("lamp", goodbye), []);
    assert_eq!(broker.network_disconnect("lamp"), []);
    assert_eq!(subscribers(&mut broker), Some(0));
    assert!(!returns_to_its_session(&mut broker, "lamp"));
}

/// 5.0 §3.14.2.2.2: "If the Session Expiry Interval is absent, the Session
/// Expiry Interval in the CONNECT packet is used."
#[test]
fn a_disconnect_that_does_not_name_an_interval_leaves_it_as_it_is() {
    for (session_expiry, stored) in [(3600, true), (u32::MAX, true), (0, false)] {
        let mut broker = home(session_expiry);
        broker.handle("lamp", disconnect(ReasonCode::Success, None));
        broker.network_disconnect("lamp");
        assert_eq!(subscribers(&mut broker), Some(usize::from(stored)));
        assert_eq!(returns_to_its_session(&mut broker, "lamp"), stored);
    }
}

/// 5.0 §3.14.2.2.2: "If the Session Expiry Interval in the CONNECT packet was
/// zero, then it is a Protocol Error to set a non-zero Session Expiry Interval
/// in the DISCONNECT packet sent by the Client. If such a non-zero Session
/// Expiry Interval is received by the Server, it does not treat it as a valid
/// DISCONNECT packet." So the Will is not deleted either (§3.1.2.5
/// `[MQTT-3.1.2-10]`).
#[test]
fn a_session_that_was_to_end_with_the_connection_cannot_be_kept_with_a_disconnect() {
    for without_property in [false, true] {
        for interval in [1, 3600, u32::MAX] {
            let mut broker = home(3600);
            // The connection before asked for more. This one counts.
            let mut lamp = ConnectV5 {
                will: Some(Will {
                    topic: "status".to_owned(),
                    payload: Bytes::from_static(b"gone"),
                    qos: AtLeastOnce,
                    retain: false,
                    properties: vec![],
                }),
                ..hello("lamp", 0)
            };
            if without_property {
                lamp.properties.clear();
            }
            broker.network_disconnect("lamp");
            broker.handle("watcher", puback(1));
            broker.connect(lamp);

            let goodbye = disconnect(ReasonCode::Success, Some(interval));
            assert_eq!(
                broker.handle("lamp", goodbye),
                [Action::Drop {
                    client_id: "lamp".to_owned(),
                    reason: ReasonCode::ProtocolError,
                }]
            );
            // The connection is closed like one that is lost.
            let lost = broker.network_disconnect("lamp");
            assert_eq!(sent(&lost, "watcher"), ["#2 gone"]);
            assert_eq!(subscribers(&mut broker), Some(0));
            assert!(!returns_to_its_session(&mut broker, "lamp"));
        }
    }
}

/// 0 after 0 is no error, and neither is a longer interval after one that was
/// not 0.
#[test]
fn a_disconnect_with_an_interval_that_is_allowed_deletes_the_will() {
    for (connect, goodbye, stored) in [(0, 0, 0), (1, u32::MAX, 1), (u32::MAX, 1, 1)] {
        let mut broker = home(connect);
        let goodbye = disconnect(ReasonCode::Success, Some(goodbye));
        assert_eq!(broker.handle("lamp", goodbye), []);
        assert_eq!(broker.network_disconnect("lamp"), []);
        assert_eq!(subscribers(&mut broker), Some(stored));
    }
}

// ---- too many -------------------------------------------------------------------------------

/// The client with this number.
fn device(number: u32) -> String {
    format!("device-{number}")
}

/// These clients connect, each subscribed to "t".
fn connect_all(broker: &mut Broker, numbers: Range<u32>) {
    for number in numbers {
        broker.connect(hello(&device(number), u32::MAX));
        broker.handle(&device(number), subscribe("t", AtLeastOnce));
    }
}

#[test]
fn a_thousand_sessions_are_stored_for_clients_that_are_away() {
    for above in [0, 1, 3] {
        let mut broker = broker();
        broker.connect_local("hub");
        connect_all(&mut broker, 0..LIMIT + above);
        // All of them are there: that is not a matter of this limit.
        assert_eq!(broker.session_count(), 1 + 1000 + above as usize);
        // The last one that connected leaves first.
        for number in (0..LIMIT + above).rev() {
            broker.network_disconnect(&device(number));
        }
        // At the limit no session is missing. Above it those have ended whose
        // clients have been away longest, with their subscriptions.
        assert_eq!(broker.session_count(), 1 + 1000);
        assert_eq!(subscribers(&mut broker), Some(1000));
        for number in 0..LIMIT + above {
            // Who comes back makes room, so nobody else has to go.
            let stored = returns_to_its_session(&mut broker, &device(number));
            assert_eq!(stored, number < LIMIT, "{above}, {number}");
        }
    }
}

/// How long a client has been away is counted from the last time it left.
#[test]
fn a_client_that_was_back_for_a_moment_is_not_the_one_away_longest() {
    let mut broker = broker();
    connect_all(&mut broker, 0..LIMIT + 2);
    for number in 0..LIMIT {
        broker.network_disconnect(&device(number));
    }
    assert!(returns_to_its_session(&mut broker, &device(0)));
    broker.network_disconnect(&device(0));
    // Two more leave. The ones away longest are now 1 and 2.
    broker.network_disconnect(&device(LIMIT));
    broker.network_disconnect(&device(LIMIT + 1));
    for (number, stored) in [(0, true), (1, false), (2, false), (3, true)] {
        let is_stored = returns_to_its_session(&mut broker, &device(number));
        assert_eq!(is_stored, stored, "{number}");
    }
}

/// A session that ends with its connection is not stored and takes nobody's
/// place, and neither does one that has ended already.
#[test]
fn a_session_that_is_not_stored_takes_nobody_s_place() {
    let mut broker = broker();
    connect_all(&mut broker, 0..LIMIT);
    for number in 0..LIMIT {
        broker.network_disconnect(&device(number));
    }
    for client_id in ["a", "b", "c"] {
        broker.connect(hello(client_id, 0));
        broker.network_disconnect(client_id);
        // The end of a connection is told twice after a DISCONNECT.
        broker.connect(hello(client_id, 3600));
        broker.handle(client_id, disconnect(ReasonCode::Success, Some(0)));
        broker.network_disconnect(client_id);
    }
    assert_eq!(broker.session_count(), 1000);
    // Neither does a client that leaves twice.
    assert!(returns_to_its_session(&mut broker, &device(7)));
    broker.handle(&device(7), disconnect(ReasonCode::Success, None));
    broker.network_disconnect(&device(7));
    assert_eq!(broker.session_count(), 1000);
    assert!(returns_to_its_session(&mut broker, &device(0)));
}

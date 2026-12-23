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

use super::{
    HUB, TestResult, broker, connack, disconnect, hello, message, puback, sent, subscribe,
};
use bytes::Bytes;
use cave_home_mqtt::broker::{Action, Broker};
use cave_home_mqtt::limits::{DEFAULT_MAX_STORED_SESSIONS, SessionLimits};
use cave_home_mqtt::packet::QoS::AtLeastOnce;
use cave_home_mqtt::v5::packet::{ConnectV5, Will};
use cave_home_mqtt::v5::reason::ReasonCode;
use std::ops::Range;
use std::time::{Duration, Instant};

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

// ---- the interval ---------------------------------------------------------------------------

const SECOND: Duration = Duration::from_secs(1);

/// A moment before so many seconds are over.
fn just_before(seconds: u32) -> Duration {
    (seconds * SECOND).saturating_sub(Duration::from_nanos(1))
}

/// 5.0 §4.1.1 `[MQTT-4.1.0-2]`: "The Server MUST discard the Session State when
/// the Network Connection is closed and the Session Expiry Interval has
/// passed."
#[test]
fn a_session_ends_when_its_interval_has_passed() {
    let start = Instant::now();
    let mut broker = home(10);
    broker.advance(start);
    // While the client is connected its session does not end, however long.
    assert_eq!(broker.next_due(), None);
    let left = start + 1000 * SECOND;
    broker.advance(left);
    broker.network_disconnect("lamp");
    assert_eq!(broker.next_due(), Some(left + 10 * SECOND));

    // Until then it is there, with its subscription.
    broker.advance(left + just_before(10));
    assert_eq!(subscribers(&mut broker), Some(1));
    // And then it is not.
    broker.advance(left + 10 * SECOND);
    assert_eq!(subscribers(&mut broker), Some(0));
    assert_eq!(broker.next_due(), None);
    assert!(!returns_to_its_session(&mut broker, "lamp"));
    assert_eq!(subscribers(&mut broker), Some(0));
}

/// 5.0 §3.1.2.11.2: "If the Session Expiry Interval is 0xFFFFFFFF [...], the
/// Session does not expire." That is how a 3.1.1 session is stored. One second
/// less is 136 years.
#[test]
fn a_session_without_an_end_does_not_end() {
    let start = Instant::now();
    let years = Duration::from_secs(136 * 365 * 24 * 60 * 60);
    for (interval, due) in [
        (u32::MAX, None),
        (
            u32::MAX - 1,
            Some(start + Duration::from_secs(4_294_967_294)),
        ),
    ] {
        let mut broker = home(interval);
        broker.advance(start);
        broker.network_disconnect("lamp");
        assert_eq!(broker.next_due(), due);
        broker.advance(start + years);
        assert!(returns_to_its_session(&mut broker, "lamp"));
    }
}

#[test]
fn a_client_that_comes_back_in_time_keeps_its_session_and_the_interval_begins_anew() {
    let start = Instant::now();
    let mut broker = home(10);
    broker.advance(start);
    broker.network_disconnect("lamp");
    broker.advance(start + 9 * SECOND);
    let back = broker.connect(hello("lamp", 20));
    assert_eq!(back, [connack("lamp", true, vec![])]);
    // The interval of before does not count any more.
    assert_eq!(broker.next_due(), None);
    broker.advance(start + 100 * SECOND);
    assert_eq!(subscribers(&mut broker), Some(1));
    // The one that was named last does, from the time the client leaves.
    broker.network_disconnect("lamp");
    assert_eq!(broker.next_due(), Some(start + 120 * SECOND));
    broker.advance(start + 120 * SECOND);
    assert_eq!(subscribers(&mut broker), Some(0));
}

/// 5.0 §3.14.2.2.2. It is the DISCONNECT that ends the connection; that the
/// connection is closed is told later and changes nothing.
#[test]
fn the_interval_of_a_disconnect_counts() {
    let start = Instant::now();
    for (connect, goodbye) in [(3600, 5), (1, 3600), (u32::MAX, 5)] {
        let mut broker = home(connect);
        broker.advance(start);
        broker.handle("lamp", disconnect(ReasonCode::Success, Some(goodbye)));
        broker.advance(start + SECOND);
        broker.network_disconnect("lamp");
        assert_eq!(broker.next_due(), Some(start + goodbye * SECOND));
        broker.advance(start + just_before(goodbye));
        assert_eq!(subscribers(&mut broker), Some(1));
        broker.advance(start + goodbye * SECOND);
        assert_eq!(subscribers(&mut broker), Some(0));
    }
    // 0xFFFFFFFF keeps the session for good.
    let mut broker = home(5);
    broker.advance(start);
    broker.handle("lamp", disconnect(ReasonCode::Success, Some(u32::MAX)));
    assert_eq!(broker.next_due(), None);
}

/// The broker says when the next session ends, and what is due ends together.
#[test]
fn sessions_end_in_the_order_of_their_ends() {
    let start = Instant::now();
    let mut broker = broker();
    broker.advance(start);
    // They leave in this order, and stay away for so many seconds.
    for (client_id, seconds) in [("a", 30), ("b", 10), ("c", 20), ("d", 10), ("e", 0)] {
        broker.connect(hello(client_id, seconds));
        broker.network_disconnect(client_id);
    }
    assert_eq!(broker.session_count(), 4);
    for (after, left, next) in [
        (9, 4, Some(10)),
        (10, 2, Some(20)),
        (11, 2, Some(20)),
        (35, 0, None),
    ] {
        broker.advance(start + after * SECOND);
        assert_eq!(broker.session_count(), left, "{after}");
        let next = next.map(|seconds| start + seconds * SECOND);
        assert_eq!(broker.next_due(), next, "{after}");
    }
}

/// The broker has no clock.
#[test]
fn without_the_time_no_interval_passes_and_the_first_time_it_is_told_counts() {
    let mut broker = home(10);
    broker.network_disconnect("lamp");
    assert_eq!(broker.next_due(), None);
    assert_eq!(subscribers(&mut broker), Some(1));
    // Who has been away until then has been since then.
    let start = Instant::now();
    broker.advance(start);
    assert_eq!(broker.next_due(), Some(start + 10 * SECOND));
    // Time does not go back.
    broker.advance(start + 5 * SECOND);
    broker.advance(start);
    broker.connect(hello("late", 10));
    broker.network_disconnect("late");
    broker.advance(start + 10 * SECOND);
    assert_eq!(broker.next_due(), Some(start + 15 * SECOND));
    assert_eq!(subscribers(&mut broker), Some(0));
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

/// The messages that waited in a session that has to go are dropped, and the
/// metrics say so. Those of a session that ends because its client wanted it to
/// are not: nobody waits for them.
#[test]
fn the_messages_of_a_session_that_has_to_go_are_counted() {
    let start = Instant::now();
    let mut broker = broker();
    broker.advance(start);
    broker.connect_local("hub");
    broker.set_session_limits(SessionLimits {
        max_stored_sessions: 2,
        ..SessionLimits::DEFAULT
    });
    for (client_id, seconds) in [("a", 5), ("b", 3600), ("c", 3600), ("d", 3600)] {
        broker.connect(hello(client_id, seconds));
        broker.handle(client_id, subscribe("t", AtLeastOnce));
    }
    let mut dropped = Vec::new();
    for client_id in ["a", "b", "c", "d"] {
        broker.network_disconnect(client_id);
        subscribers(&mut broker);
        subscribers(&mut broker);
        dropped.push(broker.metrics().deliveries_dropped);
        // "a" has ended by itself when "c" leaves.
        broker.advance(start + 5 * SECOND);
    }
    // "b" had four messages when "d" left.
    assert_eq!(dropped, [0, 0, 0, 4]);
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

#[test]
fn how_many_are_stored_can_be_set() {
    assert_eq!(DEFAULT_MAX_STORED_SESSIONS, 1000);
    for (set, stored) in [(2, 2), (1, 1), (0, 1)] {
        let mut broker = broker();
        broker.set_session_limits(SessionLimits {
            max_stored_sessions: set,
            ..SessionLimits::DEFAULT
        });
        connect_all(&mut broker, 0..5);
        for number in 0..5 {
            broker.network_disconnect(&device(number));
        }
        assert_eq!(broker.session_count(), stored, "{set}");
        assert!(returns_to_its_session(&mut broker, &device(4)), "{set}");
    }
}

/// Eight clients that come and go, in an order that is mixed up and always the
/// same, next to a plain list of who has left when. There is room for five.
#[test]
fn whoever_comes_and_goes_the_right_sessions_are_there() -> TestResult {
    /// A client that is away, and when its session ends.
    type Stored = (String, Option<Instant>);

    let start = Instant::now();
    let mut now = start;
    let mut broker = broker();
    broker.set_session_limits(SessionLimits {
        max_stored_sessions: 5,
        ..SessionLimits::DEFAULT
    });
    broker.advance(now);
    let mut stored: Vec<Stored> = Vec::new();
    let mut connected: Vec<(String, u32)> = Vec::new();
    let mut state: u64 = 2026;
    let mut next = |below: u64| {
        // Knuth's MMIX generator; the high bits are the good ones.
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    let (mut returned, mut expired, mut too_many) = (0, 0, 0);
    for _ in 0..20_000 {
        now += Duration::from_millis(next(700));
        broker.advance(now);
        let before = stored.len();
        stored.retain(|(_, end)| end.is_none_or(|end| end > now));
        expired += before - stored.len();

        let client_id = device(u32::try_from(next(8))?);
        if let Some(at) = connected.iter().position(|(id, _)| *id == client_id) {
            let (_, interval) = connected.remove(at);
            broker.network_disconnect(&client_id);
            match interval {
                0 => {}
                u32::MAX => stored.push((client_id, None)),
                seconds => stored.push((client_id, Some(now + seconds * SECOND))),
            }
            if stored.len() > 5 {
                stored.remove(0);
                too_many += 1;
            }
        } else {
            let interval = [0, 1, 2, 3, 5, u32::MAX][usize::try_from(next(6))?];
            let there = stored.iter().position(|(id, _)| *id == client_id);
            if let Some(at) = there {
                stored.remove(at);
                returned += 1;
            }
            assert_eq!(
                broker.connect(hello(&client_id, interval)),
                [connack(&client_id, there.is_some(), vec![])]
            );
            connected.push((client_id, interval));
        }
        assert_eq!(broker.session_count(), stored.len() + connected.len());
        let ends = stored.iter().filter_map(|(_, end)| *end);
        assert_eq!(broker.next_due(), ends.min());
    }
    // Each of the three has happened often.
    assert!(returned > 1000 && expired > 1000 && too_many > 100);
    Ok(())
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

// SPDX-License-Identifier: Apache-2.0
//! How long a message may wait.
//!
//! 5.0 §3.3.2.3.3: a publisher can say how many seconds its message is worth
//! something (Message Expiry Interval). "If the Message Expiry Interval has
//! passed and the Server has not managed to start onward delivery to a matching
//! subscriber, then it MUST delete the copy of the message for that subscriber
//! `[MQTT-3.3.2-5]`." And "The PUBLISH packet sent to a Client by the Server
//! MUST contain a Message Expiry Interval set to the received value minus the
//! time that the Application Message has been waiting in the Server
//! `[MQTT-3.3.2-6]`." So "open the blinds" does not reach the blinds an hour
//! late. 3.1.1 has nothing of the kind.

use super::{
    Home, broker, connack, disconnect, hello, message, puback, pubcomp, pubrec, sent, subscribe,
};
use bytes::Bytes;
use cave_home_mqtt::broker::{Action, Broker};
use cave_home_mqtt::limits::SessionLimits;
use cave_home_mqtt::packet::QoS::{self, AtLeastOnce, AtMostOnce, ExactlyOnce};
use cave_home_mqtt::v5::packet::{ConnectV5, PacketV5, PublishV5, Will};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::time::{Duration, Instant};

const SECOND: Duration = Duration::from_secs(1);

/// So many seconds and a half.
const fn and_a_half(seconds: u64) -> Duration {
    Duration::from_millis(seconds * 1000 + 500)
}

/// `payload` on "t", which is worth something for `lifetime` seconds.
fn message_for(lifetime: u32, qos: QoS, payload: &str) -> PublishV5 {
    PublishV5 {
        properties: vec![Property::MessageExpiryInterval(lifetime)],
        ..message("t", qos, None, payload)
    }
}

/// The PUBLISH packets `client_id` is sent: the payload, how many seconds are
/// left, and "again" with the DUP flag.
fn received(actions: &[Action], client_id: &str) -> Vec<String> {
    let mut messages = Vec::new();
    for action in actions {
        match action {
            Action::Send {
                client_id: receiver,
                packet: PacketV5::Publish(message),
            } if receiver == client_id => {
                let payload = String::from_utf8_lossy(&message.payload);
                let left = match message.properties[..] {
                    [] => String::new(),
                    [Property::MessageExpiryInterval(left)] => format!(" for {left}"),
                    ref other => format!(" {other:?}"),
                };
                let again = if message.dup { " again" } else { "" };
                messages.push(format!("{payload}{left}{again}"));
            }
            _ => {}
        }
    }
    messages
}

const NOTHING: [&str; 0] = [];

/// The lamp of a [`Home`] at this time, connected and subscribed to "t".
fn home(now: Instant) -> Home {
    let mut home = Home::with(hello("lamp", 3600), ExactlyOnce);
    home.broker.advance(now);
    home
}

/// The lamp comes back to its session. What it is sent.
fn come_back(home: &mut Home) -> Vec<String> {
    received(&home.broker.connect(hello("lamp", 3600)), "lamp")
}

// ---- messages that wait --------------------------------------------------------------------

#[test]
fn a_message_that_has_waited_too_long_is_not_sent() {
    let start = Instant::now();
    for (waited, arrives) in [
        (and_a_half(9), true),
        (10 * SECOND, false),
        (3000 * SECOND, false),
    ] {
        let mut home = home(start);
        home.broker.network_disconnect("lamp");
        home.publish(AtLeastOnce, "before");
        home.publish_message(&message_for(10, AtLeastOnce, "blinds open"));
        home.publish(AtLeastOnce, "after");
        home.broker.advance(start + waited);
        let mut expected = vec!["before", "after"];
        if arrives {
            expected.insert(1, "blinds open for 1");
        }
        assert_eq!(come_back(&mut home), expected, "{waited:?}");
        // It was not dropped for want of room.
        assert_eq!(home.broker.metrics().deliveries_dropped, 0);
    }
}

/// Whole seconds are counted: a message that is sent at once has the interval
/// it was published with.
#[test]
fn a_message_says_how_much_of_its_time_is_left() {
    let start = Instant::now();
    for (waited, left) in [
        (Duration::ZERO, 10),
        (Duration::from_millis(999), 10),
        (SECOND, 9),
        (and_a_half(3), 7),
        (Duration::from_nanos(9_999_999_999), 1),
    ] {
        let mut home = home(start);
        home.broker.network_disconnect("lamp");
        home.publish_message(&message_for(10, ExactlyOnce, "on"));
        home.broker.advance(start + waited);
        assert_eq!(come_back(&mut home), [format!("on for {left}")]);
    }
    // Whoever is there gets it as it was published, at any QoS.
    for qos in [AtMostOnce, AtLeastOnce, ExactlyOnce] {
        let mut home = home(start);
        let actions = home.publish_message(&message_for(10, qos, "on"));
        assert_eq!(received(&actions, "lamp"), ["on for 10"]);
        // The longest there is: 136 years.
        let actions = home.publish_message(&message_for(u32::MAX, qos, "on"));
        assert_eq!(received(&actions, "lamp"), ["on for 4294967295"]);
    }
}

/// A client that takes one message at a time: the next one waits although the
/// client is there.
#[test]
fn a_message_can_wait_too_long_for_a_client_that_is_there() {
    let start = Instant::now();
    let mut lamp = hello("lamp", 3600);
    lamp.properties.push(Property::ReceiveMaximum(1));
    let mut home = Home::with(lamp, AtLeastOnce);
    home.broker.advance(start);
    home.publish(AtLeastOnce, "a");
    for (lifetime, payload) in [(2, "b"), (30, "c"), (1, "d"), (30, "e")] {
        home.publish_message(&message_for(lifetime, AtLeastOnce, payload));
    }
    home.broker.advance(start + 2 * SECOND);
    let next = home.broker.handle("lamp", puback(1));
    assert_eq!(received(&next, "lamp"), ["c for 28"]);
    home.broker.advance(start + 5 * SECOND);
    let next = home.broker.handle("lamp", puback(2));
    assert_eq!(received(&next, "lamp"), ["e for 25"]);
}

/// A message that is worth nothing a moment later is for those who can have it
/// now.
#[test]
fn a_message_with_an_interval_of_0_is_sent_at_once_or_not_at_all() {
    let start = Instant::now();
    let mut home = home(start);
    for qos in [AtMostOnce, AtLeastOnce, ExactlyOnce] {
        let actions = home.publish_message(&message_for(0, qos, "now"));
        assert_eq!(received(&actions, "lamp"), ["now for 0"]);
    }
    home.broker.handle("lamp", puback(1));
    home.broker.handle("lamp", pubrec(2, ReasonCode::Success));
    home.broker.handle("lamp", pubcomp(2));
    home.broker.network_disconnect("lamp");
    home.publish_message(&message_for(0, AtLeastOnce, "now"));
    assert_eq!(come_back(&mut home), NOTHING);

    // So it takes nobody's room either.
    home.broker.set_session_limits(SessionLimits {
        max_waiting_messages: 1,
        ..SessionLimits::DEFAULT
    });
    home.broker.network_disconnect("lamp");
    home.publish(AtLeastOnce, "later");
    home.publish_message(&message_for(0, AtLeastOnce, "now"));
    assert_eq!(home.broker.metrics().deliveries_dropped, 0);
    assert_eq!(come_back(&mut home), ["later"]);
}

/// 5.0 §4.3.3: the sender "MUST NOT apply Message expiry if a PUBLISH packet has
/// been sent `[MQTT-4.3.3-7]`." The client may have it already, and its
/// acknowledgement belongs to the packet identifier.
#[test]
fn a_message_that_has_been_sent_comes_again_however_old_it_is() {
    let start = Instant::now();
    let mut home = home(start);
    home.publish_message(&message_for(10, AtLeastOnce, "a"));
    home.publish_message(&message_for(3000, ExactlyOnce, "b"));
    home.publish_message(&message_for(10, ExactlyOnce, "c"));
    home.broker.network_disconnect("lamp");
    home.broker.advance(start + 1000 * SECOND);
    assert_eq!(
        come_back(&mut home),
        ["a for 0 again", "b for 2000 again", "c for 0 again"]
    );
    // The exchange goes on to its end.
    assert_eq!(home.answer(puback(1)), NOTHING);
    assert_eq!(home.answer(pubrec(3, ReasonCode::Success)), ["release #3"]);
    home.broker.network_disconnect("lamp");
    home.broker.advance(start + 2000 * SECOND);
    let back = home.broker.connect(hello("lamp", 3600));
    assert_eq!(sent(&back[1..], "lamp"), ["release #3", "#2 b again"]);
}

/// Each subscriber has its own copy.
#[test]
fn one_client_can_have_what_another_one_has_missed() {
    let start = Instant::now();
    let mut home = home(start);
    home.broker.connect(hello("panel", 0));
    home.broker.handle("panel", subscribe("t", AtLeastOnce));
    home.broker.network_disconnect("lamp");
    let actions = home.publish_message(&message_for(5, AtLeastOnce, "on"));
    assert_eq!(received(&actions, "panel"), ["on for 5"]);
    home.broker.advance(start + 5 * SECOND);
    assert_eq!(come_back(&mut home), NOTHING);
}

/// At the limit on what waits, messages that are worth nothing any more are not
/// in the way of others: 10 000 of them, and one that is older.
#[test]
fn what_has_expired_makes_room_first() {
    let start = Instant::now();
    let mut home = home(start);
    home.broker.handle("lamp", subscribe("#", AtLeastOnce));
    home.broker.network_disconnect("lamp");
    home.publish_message(&message("scene", AtLeastOnce, None, "evening"));
    for number in 1..10_000 {
        let topic = format!("number/{number}");
        home.publish_message(&PublishV5 {
            topic,
            ..message_for(1, AtLeastOnce, "x")
        });
    }
    home.broker.advance(start + 2 * SECOND);
    home.publish(AtLeastOnce, "on");
    home.publish(AtLeastOnce, "off");
    assert_eq!(home.broker.metrics().deliveries_dropped, 0);
    assert_eq!(come_back(&mut home), ["evening", "on", "off"]);
}

/// Once everything that waited has expired, nothing waits: the limit can be
/// reached anew, and that is worth telling.
#[test]
fn a_session_in_which_everything_has_expired_has_room_again() {
    let start = Instant::now();
    let mut home = home(start);
    home.broker.set_session_limits(SessionLimits {
        max_waiting_messages: 2,
        ..SessionLimits::DEFAULT
    });
    home.broker.network_disconnect("lamp");
    let publish = |home: &mut Home, count: usize| {
        for _ in 0..count {
            home.publish_message(&message_for(5, AtLeastOnce, "x"));
        }
        let dropped = home.broker.metrics().deliveries_dropped;
        (home.broker.take_full_sessions().len(), dropped)
    };
    assert_eq!(publish(&mut home, 3), (1, 1));
    assert_eq!(publish(&mut home, 1), (0, 2));
    home.broker.advance(start + 5 * SECOND);
    assert_eq!(publish(&mut home, 2), (0, 2));
    assert_eq!(publish(&mut home, 1), (1, 3));
}

// ---- retained messages -----------------------------------------------------------------------

/// A broker with "hub", which publishes, and the time.
fn store(now: Instant) -> Broker {
    let mut broker = broker();
    broker.connect_local("hub");
    broker.advance(now);
    broker
}

/// Have `message` stored for its topic.
fn retain(broker: &mut Broker, message: PublishV5) {
    let message = PublishV5 {
        retain: true,
        ..message
    };
    assert!(broker.publish_local(super::HUB, &message).is_ok());
}

/// What a new subscriber of "t" gets.
fn subscriber(broker: &mut Broker, qos: QoS) -> Vec<String> {
    broker.connect(ConnectV5 {
        clean_start: true,
        ..hello("panel", 0)
    });
    received(&broker.handle("panel", subscribe("t", qos)), "panel")
}

/// 5.0 §3.3.1.3: "If the current retained message for a Topic expires, it is
/// discarded and there will be no retained message for that topic."
#[test]
fn a_retained_message_expires() {
    let start = Instant::now();
    let mut broker = store(start);
    retain(&mut broker, message_for(10, AtLeastOnce, "wet paint"));
    assert_eq!(broker.next_due(), Some(start + 10 * SECOND));
    for qos in [AtMostOnce, AtLeastOnce] {
        assert_eq!(subscriber(&mut broker, qos), ["wet paint for 10"]);
    }
    broker.advance(start + and_a_half(4));
    for qos in [AtMostOnce, AtLeastOnce] {
        assert_eq!(subscriber(&mut broker, qos), ["wet paint for 6"]);
    }
    broker.advance(start + 10 * SECOND);
    assert_eq!(subscriber(&mut broker, AtMostOnce), NOTHING);
    assert_eq!(broker.retained_count(), 0);
    assert_eq!(broker.next_due(), None);
}

/// Of a topic the last message counts, and its interval.
#[test]
fn a_retained_message_that_is_replaced_takes_its_interval_with_it() {
    let start = Instant::now();
    let mut broker = store(start);
    retain(&mut broker, message_for(10, AtLeastOnce, "a"));
    retain(&mut broker, message("t", AtLeastOnce, None, "b"));
    assert_eq!(broker.next_due(), None);
    broker.advance(start + 20 * SECOND);
    assert_eq!(subscriber(&mut broker, AtLeastOnce), ["b"]);
    retain(&mut broker, message_for(5, AtLeastOnce, "c"));
    retain(&mut broker, message_for(50, AtLeastOnce, "d"));
    broker.advance(start + 30 * SECOND);
    assert_eq!(subscriber(&mut broker, AtLeastOnce), ["d for 40"]);
    // An empty message removes it, and there is nothing left to expire.
    retain(&mut broker, message_for(5, AtLeastOnce, ""));
    assert_eq!(broker.retained_count(), 0);
    assert_eq!(broker.next_due(), None);
}

// ---- Wills, and no time -----------------------------------------------------------------------

/// 5.0 §3.1.3.2.4: the interval of a Will "is sent as the Publication Expiry
/// Interval when the Server publishes the Will Message." Until then it does
/// not pass.
#[test]
fn the_interval_of_a_will_begins_when_the_will_is_published() {
    let start = Instant::now();
    let mut broker = store(start);
    broker.connect(hello("lamp", 3600));
    broker.handle("lamp", subscribe("t", AtLeastOnce));
    broker.network_disconnect("lamp");
    broker.connect(ConnectV5 {
        will: Some(Will {
            topic: "t".to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: true,
            properties: vec![
                Property::WillDelayInterval(30),
                Property::MessageExpiryInterval(10),
            ],
        }),
        ..hello("plug", 3600)
    });
    broker.advance(start + 100 * SECOND);
    let goodbye = disconnect(ReasonCode::DisconnectWithWill, None);
    broker.handle("plug", goodbye);
    broker.network_disconnect("plug");
    // Published after 30 seconds, it waits for 5 and is stored for 10.
    broker.advance(start + 130 * SECOND);
    broker.advance(start + 135 * SECOND);
    assert_eq!(subscriber(&mut broker, AtLeastOnce), ["gone for 5"]);
    let back = broker.connect(hello("lamp", 3600));
    assert_eq!(received(&back, "lamp"), ["gone for 5"]);
    broker.advance(start + 140 * SECOND);
    assert_eq!(subscriber(&mut broker, AtLeastOnce), NOTHING);
}

/// Without the time nothing expires, and the interval is passed on as it is.
#[test]
fn without_the_time_no_message_expires() {
    let mut home = Home::with(hello("lamp", 3600), AtLeastOnce);
    home.broker.network_disconnect("lamp");
    let message = message_for(1, AtLeastOnce, "on");
    home.publish_message(&message);
    retain(&mut home.broker, message);
    assert_eq!(home.broker.next_due(), None);
    let back = home.broker.connect(hello("lamp", 3600));
    assert_eq!(back[0], connack("lamp", true, vec![]));
    assert_eq!(received(&back, "lamp"), ["on for 1", "on for 1"]);
    assert_eq!(subscriber(&mut home.broker, AtLeastOnce), ["on for 1"]);
}

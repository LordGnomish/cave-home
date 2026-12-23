// SPDX-License-Identifier: Apache-2.0
//! How many messages wait in a session, and which of them go first when there
//! are too many.
//!
//! 5.0 §4.1.1 and 3.1.1 §4.1: "The storage capabilities of Client and Server
//! implementations will of course have limits in terms of capacity". Those of
//! this broker are 10 000 messages and 16 MiB for each client, whether it is
//! away or slow, unless they are set otherwise.

use super::{Home, TestResult, hello, message, puback, sent, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::Action;
use cave_home_mqtt::limits::{
    DEFAULT_MAX_WAITING_BYTES, DEFAULT_MAX_WAITING_MESSAGES, SessionLimits,
};
use cave_home_mqtt::packet::QoS::{AtLeastOnce, AtMostOnce};
use cave_home_mqtt::v5::packet::{ConnectV5, PacketV5, PublishV5};
use cave_home_mqtt::v5::property::Property;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

/// So many messages wait for a client.
const LIMIT: usize = 10_000;

/// So many are under way to it besides, while it is connected.
const UNDER_WAY: usize = 100;

const MIB: usize = 1024 * 1024;

/// A lamp whose session is kept for an hour, subscribed to everything.
fn home() -> Home {
    let mut home = Home::with(hello("lamp", 3600), AtLeastOnce);
    home.broker.handle("lamp", subscribe("#", AtLeastOnce));
    home
}

/// The same, and no more than `count` messages wait for a client.
fn home_with_room_for(count: usize) -> Home {
    let mut home = home();
    home.broker.set_session_limits(SessionLimits {
        max_waiting_messages: count,
        ..SessionLimits::DEFAULT
    });
    home
}

impl Home {
    /// The lamp loses its connection.
    fn leave(&mut self) {
        self.broker.network_disconnect("lamp");
    }

    /// Publish these numbers, each on a topic of its own.
    fn publish_numbers(&mut self, numbers: Range<usize>) {
        for number in numbers {
            let topic = format!("number/{number}");
            let number = number.to_string();
            self.publish_message(&message(&topic, AtLeastOnce, None, &number));
        }
    }

    /// The lamp comes back and acknowledges everything it is sent: the
    /// messages, in order.
    fn come_back(&mut self) -> Vec<PublishV5> {
        let actions = self.broker.connect(hello("lamp", 3600));
        self.read(actions)
    }

    /// How many messages have been dropped on their way to a client, as the
    /// metrics have it.
    fn dropped(&self) -> Option<String> {
        let metrics = self.broker.prometheus();
        let mut lines = metrics.lines();
        lines
            .find_map(|line| line.strip_prefix("mqtt_deliveries_dropped_total "))
            .map(str::to_owned)
    }
}

/// The payloads, as text.
fn payloads(messages: &[PublishV5]) -> Vec<String> {
    messages
        .iter()
        .map(|message| String::from_utf8_lossy(&message.payload).into_owned())
        .collect()
}

/// These numbers as payloads.
fn numbers(numbers: Range<usize>) -> Vec<String> {
    numbers.map(|number| number.to_string()).collect()
}

// ---- the number --------------------------------------------------------------------------

#[test]
fn ten_thousand_messages_wait_for_a_client_that_is_away() {
    for above in [0, 1, 7] {
        let mut home = home();
        home.leave();
        home.publish_numbers(0..LIMIT + above);
        // At the limit nothing is missing. Above it the oldest make room.
        assert_eq!(home.dropped(), Some(above.to_string()));
        assert_eq!(payloads(&home.come_back()), numbers(above..LIMIT + above));
    }
}

/// A client that is connected and acknowledges nothing has a hundred messages
/// under way. They are not among those that wait, and are not dropped: their
/// packet identifiers are in use until they are acknowledged (5.0 §2.2.1).
#[test]
fn ten_thousand_messages_wait_behind_those_that_are_under_way() {
    let mut home = home();
    home.publish_numbers(0..UNDER_WAY + LIMIT);
    assert_eq!(home.dropped().as_deref(), Some("0"));
    home.publish_numbers(UNDER_WAY + LIMIT..UNDER_WAY + LIMIT + 1);
    assert_eq!(home.dropped().as_deref(), Some("1"));
    // The connection is lost, and what was under way comes again. The one
    // behind it is missing.
    home.leave();
    let mut expected = numbers(0..UNDER_WAY);
    expected.extend(numbers(UNDER_WAY + 1..UNDER_WAY + LIMIT + 1));
    assert_eq!(payloads(&home.come_back()), expected);
}

#[test]
fn once_the_client_has_taken_what_waited_everything_goes_on_as_before() {
    let mut home = home();
    home.leave();
    home.publish_numbers(0..LIMIT + 1);
    assert_eq!(home.come_back().len(), LIMIT);

    // A message is sent as it comes, and there is room for the next ones.
    for number in ["a", "b", "c"] {
        let sent = home.publish(AtLeastOnce, number);
        assert_eq!(payloads(&home.read(sent)), [number]);
    }
    home.leave();
    home.publish_numbers(0..LIMIT);
    assert_eq!(home.dropped().as_deref(), Some("1"));
    assert_eq!(payloads(&home.come_back()), numbers(0..LIMIT));
}

#[test]
fn the_number_can_be_set() {
    assert_eq!(DEFAULT_MAX_WAITING_MESSAGES, LIMIT);
    // The newest message always waits: 0 is the same as 1.
    for (set, room) in [(3, 3), (2, 2), (1, 1), (0, 1)] {
        let mut home = home_with_room_for(set);
        home.leave();
        home.publish_numbers(0..room);
        assert_eq!(home.dropped().as_deref(), Some("0"), "{set}");
        home.publish_numbers(room..room + 1);
        assert_eq!(home.dropped().as_deref(), Some("1"), "{set}");
        assert_eq!(payloads(&home.come_back()), numbers(1..room + 1), "{set}");
    }
}

// ---- the memory --------------------------------------------------------------------------

/// Sixteen messages of 1 MiB are more than 16 MiB: a message takes more memory
/// than its payload. Fifteen are less.
#[test]
fn sixteen_mebibytes_wait_for_a_client() {
    let mut home = home();
    home.leave();
    let payload = Bytes::from(vec![b'x'; MIB]);
    let topics: Vec<String> = (0..40).map(|number| format!("large/{number}")).collect();
    for topic in &topics {
        home.publish_message(&PublishV5 {
            payload: payload.clone(),
            ..message(topic, AtLeastOnce, None, "")
        });
    }
    assert_eq!(home.dropped().as_deref(), Some("25"));
    let read = home.come_back();
    let arrived: Vec<&str> = read.iter().map(|message| &*message.topic).collect();
    assert_eq!(arrived, topics[25..]);
}

/// What a message counts as to the byte is tested in `broker::outgoing`.
#[test]
fn the_memory_can_be_set() {
    assert_eq!(DEFAULT_MAX_WAITING_BYTES, 16 * MIB);
    let mut home = home();
    home.broker.set_session_limits(SessionLimits {
        max_waiting_bytes: 100_000,
        ..SessionLimits::DEFAULT
    });
    home.leave();
    let payload = "x".repeat(30_000);
    for topic in ["1", "2", "3"] {
        home.publish_message(&message(topic, AtLeastOnce, None, &payload));
    }
    assert_eq!(home.dropped().as_deref(), Some("0"));
    // The fourth one does not fit next to them.
    home.publish_message(&message("4", AtLeastOnce, None, &payload));
    assert_eq!(home.dropped().as_deref(), Some("1"));
    assert_eq!(home.come_back().len(), 3);
}

/// As with the queue of a connection: what is alone is kept whatever its size.
#[test]
fn a_message_that_is_larger_than_the_limit_waits_alone() {
    let mut home = home();
    home.leave();
    let large = PublishV5 {
        payload: Bytes::from(vec![b'x'; 17 * MIB]),
        ..message("large", AtLeastOnce, None, "")
    };
    home.publish_numbers(0..3);
    home.publish_message(&large);
    assert_eq!(home.dropped().as_deref(), Some("3"));
    // The next one does not fit next to it, and is newer.
    home.publish_numbers(3..4);
    assert_eq!(home.dropped().as_deref(), Some("4"));
    assert_eq!(payloads(&home.come_back()), ["3"]);
    // Alone it arrives.
    home.leave();
    home.publish_message(&large);
    assert_eq!(home.come_back().len(), 1);
}

// ---- what goes first ---------------------------------------------------------------------

/// A lamp is away for an hour. It has been told once which scene to show, and
/// all the time how bright to be. When it is back it is told the scene and the
/// last brightness.
#[test]
fn a_message_that_a_newer_one_replaces_goes_first() {
    let mut home = home();
    home.leave();
    home.publish_message(&message("lamp/scene", AtLeastOnce, None, "evening"));
    for percent in 0..3 * LIMIT {
        let percent = percent.to_string();
        home.publish_message(&message("lamp/brightness", AtLeastOnce, None, &percent));
    }
    home.publish_message(&message("lamp/colour", AtLeastOnce, None, "warm"));

    let read = payloads(&home.come_back());
    assert_eq!(read.len(), LIMIT);
    assert_eq!(read[0], "evening");
    // Of the brightness the last ones are left, in their order.
    assert_eq!(read[1..LIMIT - 1], numbers(2 * LIMIT + 2..3 * LIMIT));
    assert_eq!(read[LIMIT - 1], "warm");
}

/// The CONNECT of a lamp that takes this many messages at a time.
fn slow(receive_maximum: u16) -> ConnectV5 {
    let mut lamp = hello("lamp", 3600);
    lamp.properties
        .push(Property::ReceiveMaximum(receive_maximum));
    lamp
}

/// A lamp that acknowledges late, loses its connection and comes back, in an
/// order that is mixed up and always the same. Whatever happens, a message is
/// sent to it or counted as dropped, they arrive in the order in which they were
/// published, and the last one of every topic is among them.
#[test]
fn what_is_left_arrives_in_order_and_the_newest_message_of_a_topic_always() -> TestResult {
    const TOPICS: u64 = 8;
    let mut home = home_with_room_for(16);
    let mut state: u64 = 2026;
    let mut published: u64 = 0;
    let mut newest = BTreeMap::new();
    let mut arrived: Vec<(u64, String)> = Vec::new();
    // What is on its way to the lamp, and is lost with the connection.
    let mut coming = VecDeque::from(home.broker.connect(slow(3)));
    let mut connected = true;
    for _ in 0..30_000 {
        // Knuth's MMIX generator; the high bits are the good ones.
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        match (state >> 40) % 16 {
            0 if connected => {
                home.leave();
                coming.clear();
                connected = false;
            }
            1 if !connected => {
                coming.extend(home.broker.connect(slow(3)));
                connected = true;
            }
            2..=9 => {
                published += 1;
                let topic = format!("t{}", (state >> 50) % TOPICS);
                let message = message(&topic, AtLeastOnce, None, &published.to_string());
                coming.extend(home.publish_message(&message));
                newest.insert(topic, published);
            }
            _ => {
                if let Some(Action::Send {
                    packet: PacketV5::Publish(message),
                    ..
                }) = coming.pop_front()
                {
                    let id = message.packet_id.ok_or("no packet identifier")?;
                    coming.extend(home.broker.handle("lamp", puback(id)));
                    let number = std::str::from_utf8(&message.payload)?.parse()?;
                    // What it has read it has acknowledged, so nothing it has
                    // comes again.
                    arrived.push((number, message.topic));
                }
            }
        }
    }
    if !connected {
        coming.extend(home.broker.connect(slow(3)));
    }
    for message in home.read(coming.into()) {
        arrived.push((
            std::str::from_utf8(&message.payload)?.parse()?,
            message.topic,
        ));
    }

    assert!(arrived.is_sorted_by(|a, b| a.0 < b.0));
    let dropped = home.broker.metrics().deliveries_dropped;
    assert_eq!(u64::try_from(arrived.len())? + dropped, published);
    assert!(dropped > 1000, "{dropped}");
    let last: BTreeMap<String, u64> = arrived.into_iter().map(|(n, topic)| (topic, n)).collect();
    assert_eq!(last, newest);
    Ok(())
}

// ---- who is told -------------------------------------------------------------------------

/// The sessions that have reached the limit since the last time.
fn full(home: &mut Home) -> Vec<String> {
    home.broker.take_full_sessions().into_iter().collect()
}

const NOBODY: [&str; 0] = [];

#[test]
fn a_session_that_reaches_the_limit_is_named_once() {
    let mut home = home_with_room_for(3);
    home.broker.connect(slow(1));
    // One message is under way, and three wait.
    home.publish_numbers(0..4);
    assert_eq!(full(&mut home), NOBODY);
    home.publish_numbers(4..5);
    assert_eq!(full(&mut home), ["lamp"]);
    // Not again for the next ones, nor when it is away and comes back ...
    home.publish_numbers(5..20);
    home.leave();
    home.publish_numbers(20..30);
    home.broker.connect(slow(1));
    // ... nor when it takes some of them and the limit is reached once more.
    assert_eq!(home.answer(puback(1)), ["#2 27"]);
    assert_eq!(home.answer(puback(2)), ["#3 28"]);
    home.publish_numbers(30..33);
    assert_eq!(full(&mut home), NOBODY);
    assert_eq!(home.broker.metrics().deliveries_dropped, 27);

    // Nothing waits when it has been sent everything. From then on it counts
    // anew.
    assert_eq!(home.answer(puback(3)), ["#4 30"]);
    assert_eq!(home.answer(puback(4)), ["#5 31"]);
    assert_eq!(home.answer(puback(5)), ["#6 32"]);
    home.publish_numbers(33..36);
    assert_eq!(full(&mut home), NOBODY);
    home.publish_numbers(36..37);
    assert_eq!(full(&mut home), ["lamp"]);
}

#[test]
fn every_session_that_reaches_the_limit_is_named_and_none_that_has_ended() {
    let mut home = home_with_room_for(1);
    for client_id in ["b", "a", "c"] {
        home.broker.connect(hello(client_id, 3600));
        home.broker.handle(client_id, subscribe("#", AtLeastOnce));
        home.broker.network_disconnect(client_id);
    }
    home.publish_numbers(0..2);
    // "c" begins a new session, and its old one is gone.
    home.broker.connect(ConnectV5 {
        clean_start: true,
        ..hello("c", 3600)
    });
    assert_eq!(full(&mut home), ["a", "b"]);
    // The new one can reach the limit as well.
    home.broker.handle("c", subscribe("#", AtLeastOnce));
    home.broker.network_disconnect("c");
    home.publish_numbers(2..4);
    assert_eq!(full(&mut home), ["c"]);
}

// ---- everybody else ----------------------------------------------------------------------

/// One client that is away does not cost another one a message.
#[test]
fn the_other_clients_have_every_message() {
    let mut home = home();
    home.broker.connect(hello("radio", 0));
    home.broker.handle("radio", subscribe("#", AtLeastOnce));
    home.leave();
    for number in 0..LIMIT + 1000 {
        let text = number.to_string();
        let actions = home.publish(AtLeastOnce, &text);
        let id = u16::try_from(number + 1).unwrap_or_default();
        assert_eq!(sent(&actions, "radio"), [format!("#{id} {text}")]);
        home.broker.handle("radio", puback(id));
    }
    assert_eq!(home.dropped().as_deref(), Some("1000"));
}

/// At `QoS` 0 nothing waits: a client that is there has the message at once,
/// however many wait for it, and one that is away does not get it (5.0 §4.1).
#[test]
fn messages_at_qos_0_neither_wait_nor_go_first() {
    let mut home = home();
    home.publish_numbers(0..UNDER_WAY + LIMIT);
    for payload in ["a", "b"] {
        assert_eq!(home.say(AtMostOnce, payload), [payload]);
    }
    assert_eq!(home.dropped().as_deref(), Some("0"));
    home.leave();
    assert_eq!(home.say(AtMostOnce, "c"), [""; 0]);
    assert_eq!(home.dropped().as_deref(), Some("0"));
    let read = payloads(&home.come_back());
    assert_eq!(read, numbers(0..UNDER_WAY + LIMIT));
}

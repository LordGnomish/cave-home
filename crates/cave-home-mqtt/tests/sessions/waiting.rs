// SPDX-License-Identifier: Apache-2.0
//! How many messages wait in a session, and which of them go first when there
//! are too many.
//!
//! 5.0 §4.1.1 and 3.1.1 §4.1: "The storage capabilities of Client and Server
//! implementations will of course have limits in terms of capacity". Those of
//! this broker are 10 000 messages and 16 MiB for each client, whether it is
//! away or slow, unless they are set otherwise.

use super::{Home, hello, message, puback, sent, subscribe};
use bytes::Bytes;
use cave_home_mqtt::packet::QoS::{AtLeastOnce, AtMostOnce};
use cave_home_mqtt::v5::packet::PublishV5;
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

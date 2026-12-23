// SPDX-License-Identifier: Apache-2.0
//! How many subscriptions a session may have, and how many messages at `QoS` 2 a
//! client may leave unreleased.

use super::{TestResult, broker, hello, message, pubrel, subscribe};
use cave_home_mqtt::broker::{Action, Broker};
use cave_home_mqtt::limits::{
    DEFAULT_MAX_SUBSCRIPTION_BYTES, DEFAULT_MAX_SUBSCRIPTIONS, DEFAULT_RECEIVE_MAXIMUM,
    SessionLimits,
};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::{PacketV5, PublishV5};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;

/// A broker with `limits` to which "app" is connected.
fn with(limits: SessionLimits) -> Broker {
    let mut broker = broker();
    broker.set_session_limits(limits);
    broker.connect(hello("app", 3600));
    broker
}

/// The Reason Code "app" is answered with when it subscribes to `filter`.
fn answer(broker: &mut Broker, client_id: &str, filter: &str) -> Option<ReasonCode> {
    let actions = broker.handle(client_id, subscribe(filter, QoS::AtLeastOnce));
    actions.iter().find_map(|action| match action {
        Action::Send {
            packet: PacketV5::SubAck(ack),
            ..
        } => ack.reason_codes.first().copied(),
        _ => None,
    })
}

const GRANTED: Option<ReasonCode> = Some(ReasonCode::GrantedQoS1);
const REFUSED: Option<ReasonCode> = Some(ReasonCode::QuotaExceeded);

#[test]
fn the_defaults() {
    let limits = SessionLimits::DEFAULT;
    assert_eq!(limits.max_subscriptions, DEFAULT_MAX_SUBSCRIPTIONS);
    assert_eq!(limits.max_subscriptions, 4096);
    assert_eq!(
        limits.max_subscription_bytes,
        DEFAULT_MAX_SUBSCRIPTION_BYTES
    );
    assert_eq!(limits.max_subscription_bytes, 1 << 20);
    assert_eq!(limits.receive_maximum, DEFAULT_RECEIVE_MAXIMUM);
    assert_eq!(limits.receive_maximum, 1000);
}

/// 5.0 §3.9.3: 0x97, Quota exceeded. The other subscriptions stay, and one of
/// them can still be changed or given up.
#[test]
fn a_session_has_so_many_subscriptions_and_no_more() {
    let mut broker = with(SessionLimits {
        max_subscriptions: 3,
        ..SessionLimits::DEFAULT
    });
    for (filter, expected) in [
        ("a", GRANTED),
        ("b", GRANTED),
        ("c/#", GRANTED),
        ("d", REFUSED),
        ("b", GRANTED),
        ("d", REFUSED),
    ] {
        assert_eq!(answer(&mut broker, "app", filter), expected, "{filter}");
    }
    broker.connect(hello("hub", 0));
    for (topic, receivers) in [("a", 1), ("d", 0)] {
        let actions = broker.handle(
            "hub",
            PacketV5::Publish(message(topic, QoS::AtMostOnce, None, "1")),
        );
        assert_eq!(actions.len(), receivers, "{topic}");
    }
    broker.handle(
        "app",
        PacketV5::Unsubscribe(cave_home_mqtt::v5::packet::UnsubscribeV5 {
            packet_id: 1,
            properties: vec![],
            topic_filters: vec!["a".to_owned()],
        }),
    );
    assert_eq!(answer(&mut broker, "app", "d"), GRANTED);
    // Another client has its own, and the program itself has no limit.
    assert_eq!(answer(&mut broker, "hub", "a"), GRANTED);
    broker.connect_local("program");
    for number in 0..10 {
        let filter = number.to_string();
        assert_eq!(answer(&mut broker, "$local/program", &filter), GRANTED);
    }
}

/// A topic filter can have 65 535 bytes (5.0 and 3.1.1 §4.7.3).
#[test]
fn the_topic_filters_of_a_session_take_so_much_memory_and_no_more() {
    // A subscription counts as 32 bytes, its filter and 32 for the allocation.
    for (max_subscription_bytes, last) in [(3 * 1064, GRANTED), (3 * 1064 - 1, REFUSED)] {
        let mut broker = with(SessionLimits {
            max_subscription_bytes,
            ..SessionLimits::DEFAULT
        });
        let filter = |number| format!("{number:01000}");
        assert_eq!(answer(&mut broker, "app", &filter(1)), GRANTED);
        assert_eq!(answer(&mut broker, "app", &filter(2)), GRANTED);
        assert_eq!(answer(&mut broker, "app", &filter(3)), last);
        assert_eq!(answer(&mut broker, "app", &filter(2)), GRANTED);
    }
}

/// The message "app" sends at `QoS` 2 under `packet_id`.
fn press(packet_id: u16) -> PacketV5 {
    PacketV5::Publish(message("t", QoS::ExactlyOnce, Some(packet_id), "1"))
}

/// Whether the answer is to end the connection, which 5.0 §3.3.4 has 0x93 for,
/// Receive Maximum exceeded.
fn is_the_end(actions: &[Action]) -> bool {
    *actions
        == [Action::Drop {
            client_id: "app".to_owned(),
            reason: ReasonCode::ReceiveMaximumExceeded,
        }]
}

#[test]
fn a_client_leaves_so_many_messages_unreleased_and_no_more() {
    let mut broker = with(SessionLimits {
        receive_maximum: 3,
        ..SessionLimits::DEFAULT
    });
    for packet_id in [1, 2, 3] {
        assert!(!is_the_end(&broker.handle("app", press(packet_id))));
    }
    // One it sends again is not one more, and QoS 1 is done with at once.
    let again = PublishV5 {
        dup: true,
        ..message("t", QoS::ExactlyOnce, Some(2), "1")
    };
    assert!(!is_the_end(&broker.handle("app", PacketV5::Publish(again))));
    for packet_id in 10..20 {
        let message = message("t", QoS::AtLeastOnce, Some(packet_id), "1");
        assert!(!is_the_end(
            &broker.handle("app", PacketV5::Publish(message))
        ));
    }
    broker.handle("app", pubrel(2));
    assert!(!is_the_end(&broker.handle("app", press(4))));
    // It has reached nobody, and nobody is asked about it.
    let received = broker.metrics().messages_received;
    assert!(is_the_end(&broker.handle("app", press(5))));
    assert_eq!(broker.metrics().messages_received, received);
}

/// 5.0 §4.9: a client that has a new connection may send as many as it has been
/// told, whatever is left from the one before. That is not to go on for ever.
#[test]
fn a_new_connection_begins_to_count_anew() {
    let mut broker = with(SessionLimits {
        receive_maximum: 2,
        ..SessionLimits::DEFAULT
    });
    for (first, is_over) in [(1, false), (3, false), (5, true)] {
        let mut ends = [first, first + 1].map(|id| is_the_end(&broker.handle("app", press(id))));
        assert_eq!(ends, [is_over; 2], "{first}");
        broker.network_disconnect("app");
        broker.connect(hello("app", 3600));
        // It releases the old ones first (§4.6), and there is room again.
        if is_over {
            broker.handle("app", pubrel(1));
            broker.handle("app", pubrel(2));
            ends = [first, first + 1].map(|id| is_the_end(&broker.handle("app", press(id))));
            assert_eq!(ends, [false; 2]);
        }
    }
}

/// 5.0 §3.2.2.3.3.
#[test]
fn a_client_is_told_how_many() -> TestResult {
    for (receive_maximum, told) in [
        (1000, Some(1000)),
        (7, Some(7)),
        // 0 is a Protocol Error, and is taken as 1.
        (0, Some(1)),
        // "If the Receive Maximum value is absent, then its value defaults to
        // 65,535."
        (u16::MAX, None),
    ] {
        let mut broker = broker();
        broker.set_session_limits(SessionLimits {
            receive_maximum,
            ..SessionLimits::DEFAULT
        });
        let actions = broker.connect(hello("app", 0));
        let Some(Action::Send {
            packet: PacketV5::ConnAck(ack),
            ..
        }) = actions.first()
        else {
            return Err("no CONNACK".into());
        };
        let expected: Vec<Property> = told.map(Property::ReceiveMaximum).into_iter().collect();
        assert_eq!(ack.properties, expected);
    }
    Ok(())
}

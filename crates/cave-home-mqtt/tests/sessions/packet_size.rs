// SPDX-License-Identifier: Apache-2.0
//! Messages that are larger than a client takes them.
//!
//! 5.0 §3.1.2.11.4: "The Server MUST NOT send packets exceeding Maximum Packet
//! Size to the Client `[MQTT-3.1.2-24]`", and "Where a Packet is too large to
//! send, the Server MUST discard it without sending it and then behave as if
//! it had completed sending that Application Message `[MQTT-3.1.2-25]`." A
//! client that is sent a larger one closes the connection, and a message at
//! `QoS` 1 or 2 would come again each time it returns to its session.
//!
//! The Maximum Packet Size is a property of the CONNECT. 3.1.1 has none.

use super::{Home, connack, hello, message, puback, pubcomp, pubrec, send, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::Action;
use cave_home_mqtt::packet::QoS::{AtLeastOnce, AtMostOnce, ExactlyOnce};
use cave_home_mqtt::v5::codec::encode_v5;
use cave_home_mqtt::v5::packet::{ConnAckV5, ConnectV5, PacketV5, PublishV5};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;

const NOTHING: [&str; 0] = [];

/// The CONNECT of "lamp" with this Maximum Packet Size, for a session that
/// lasts an hour.
fn lamp(max_packet_size: u32) -> ConnectV5 {
    let mut lamp = hello("lamp", 3600);
    lamp.properties
        .push(Property::MaximumPacketSize(max_packet_size));
    lamp
}

/// Whether the lamp is sent `message` when it takes packets of up to `max`
/// bytes.
fn is_sent(message: &PublishV5, max: usize) -> Result<bool, Box<dyn std::error::Error>> {
    let mut home = Home::with(lamp(u32::try_from(max)?), ExactlyOnce);
    let routed = home.broker.publish_local(super::HUB, message);
    let (subscribers, actions) = routed.map_err(|reason| format!("{reason:?}"))?;
    // The publisher learns that there is a subscriber either way.
    assert_eq!(subscribers, 1);
    Ok(!actions.is_empty())
}

#[test]
fn a_message_is_sent_if_its_packet_is_not_larger_than_the_client_takes() -> super::TestResult {
    let plain = message("t", AtMostOnce, None, "21.5");
    let properties = vec![
        Property::PayloadFormatIndicator(1),
        Property::ContentType("text/plain".to_owned()),
        Property::UserProperty("unit".to_owned(), "°C".to_owned()),
    ];
    for qos in [AtMostOnce, AtLeastOnce, ExactlyOnce] {
        // Around the lengths at which the Remaining Length takes a byte more
        // (5.0 §1.5.5), and with a property block.
        for payload in [
            0, 100, 121, 122, 123, 124, 200, 16_377, 16_378, 16_379, 16_380,
        ] {
            for properties in [vec![], properties.clone()] {
                let message = PublishV5 {
                    qos,
                    properties,
                    payload: Bytes::from(vec![0x5a; payload]),
                    ..plain.clone()
                };
                let on_the_wire = encode_v5(&PacketV5::Publish(PublishV5 {
                    packet_id: (qos != AtMostOnce).then_some(1),
                    ..message.clone()
                }))?
                .len();
                let case = format!("{qos:?}, {payload} bytes, {on_the_wire} on the wire");
                assert!(is_sent(&message, on_the_wire)?, "{case}");
                assert!(!is_sent(&message, on_the_wire - 1)?, "{case}");
            }
        }
    }
    Ok(())
}

/// It takes neither a place nor a packet identifier.
#[test]
fn a_message_that_is_too_large_holds_up_nothing() {
    let mut small = lamp(20);
    small.properties.push(Property::ReceiveMaximum(1));
    let mut home = Home::with(small, ExactlyOnce);
    let large = "a payload that does not fit into twenty bytes";
    assert_eq!(home.say(AtLeastOnce, large), NOTHING);
    assert_eq!(home.say(AtLeastOnce, "a"), ["#1 a"]);
    assert_eq!(home.say(ExactlyOnce, large), NOTHING);
    assert_eq!(home.say(AtLeastOnce, "b"), NOTHING);
    assert_eq!(home.say(AtMostOnce, large), NOTHING);
    // The large one between them is passed over.
    assert_eq!(home.answer(puback(1)), ["#2 b"]);
    // The metrics count the three as dropped on their way.
    assert_eq!(home.broker.metrics().deliveries_dropped, 3);
}

/// The size is that of the present network connection. What was under way is
/// acknowledged as far as the broker is concerned when the client does not
/// take it any more.
#[test]
fn what_does_not_fit_on_the_next_connection_does_not_come_again() {
    let large = "a payload that does not fit into twenty bytes";
    let mut home = Home::with(lamp(1000), ExactlyOnce);
    assert_eq!(home.say(AtLeastOnce, large), [format!("#1 {large}")]);
    assert_eq!(home.say(ExactlyOnce, "a"), ["#2 a"]);
    assert_eq!(home.say(ExactlyOnce, large), [format!("#3 {large}")]);
    assert_eq!(home.answer(pubrec(3, ReasonCode::Success)), ["release #3"]);
    home.broker.network_disconnect("lamp");
    assert_eq!(home.say(AtLeastOnce, large), NOTHING);
    assert_eq!(home.say(AtLeastOnce, "b"), NOTHING);

    let returned = home.broker.connect(lamp(20));
    assert_eq!(
        super::sent(&returned[1..], "lamp"),
        ["release #3", "#2 a again", "#4 b"]
    );
    // Nothing of the large ones is left. One was dropped when it was to come
    // again, one before it was sent; the lamp has the third one.
    assert_eq!(home.broker.metrics().deliveries_dropped, 2);
    for packet in [pubcomp(3), pubrec(2, ReasonCode::QuotaExceeded), puback(4)] {
        assert_eq!(home.answer(packet), NOTHING);
    }
    home.broker.network_disconnect("lamp");
    assert_eq!(
        home.broker.connect(lamp(1000)),
        [connack("lamp", true, vec![])]
    );
}

#[test]
fn a_retained_message_that_is_too_large_is_left_out() {
    let mut home = Home::with(lamp(21), AtMostOnce);
    for (topic, payload) in [("s/1", "on"), ("s/2", "a payload that is longer")] {
        for qos in [AtMostOnce, AtLeastOnce] {
            let state = PublishV5 {
                retain: true,
                ..message(&format!("{topic}/{qos:?}"), qos, None, payload)
            };
            assert!(home.broker.publish_local(super::HUB, &state).is_ok());
        }
    }
    // "on" on "s/1/AtMostOnce" makes a packet of 21 bytes, and on
    // "s/1/AtLeastOnce" one of 24.
    let subscribed = home.broker.handle("lamp", subscribe("s/#", AtLeastOnce));
    assert_eq!(super::sent(&subscribed[1..], "lamp"), ["on"]);
}

/// 5.0 §3.1.2.11.4: "It is a Protocol Error to include the Maximum Packet Size
/// more than once, or for the value to be set to zero."
#[test]
fn a_maximum_packet_size_of_0_is_refused_as_a_protocol_error() {
    let mut broker = super::broker();
    let connack = ConnAckV5 {
        session_present: false,
        reason_code: ReasonCode::ProtocolError,
        properties: vec![],
    };
    assert_eq!(
        broker.connect(lamp(0)),
        [
            send("lamp", PacketV5::ConnAck(connack)),
            Action::Drop {
                client_id: "lamp".to_owned(),
                reason: ReasonCode::ProtocolError,
            },
        ]
    );
    assert_eq!(broker.session_count(), 0);
}

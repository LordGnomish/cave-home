// SPDX-License-Identifier: Apache-2.0
//! How many messages at `QoS` 1 and 2 are under way to a client at a time.
//!
//! 5.0 §3.3.4 `[MQTT-3.3.4-9]`: "The Server MUST NOT send more than Receive
//! Maximum `QoS` 1 and `QoS` 2 PUBLISH packets for which it has not received
//! PUBACK, PUBCOMP, or PUBREC with a Reason Code of 128 or greater from the
//! Client." The Receive Maximum is a property of the CONNECT (§3.1.2.11.3),
//! 65 535 when it is absent, and 3.1.1 has none. The broker has a limit of its
//! own next to it, as "The Server might choose to send fewer than Receive
//! Maximum messages" (§3.3.4): 100 messages, unless it is told otherwise.

use super::{Home, broker, connack, hello, message, open_auth, send, subscribe};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::limits::{DEFAULT_MAX_IN_FLIGHT, SessionLimits};
use cave_home_mqtt::packet::QoS::{self, AtLeastOnce, AtMostOnce, ExactlyOnce};
use cave_home_mqtt::v5::packet::{
    ConnAckV5, ConnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5, PublishV5,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;

/// The limit of the broker's own.
const OWN_LIMIT: usize = 100;

/// The CONNECT of "lamp" with this Receive Maximum.
fn lamp(receive_maximum: u16) -> ConnectV5 {
    ConnectV5 {
        properties: vec![Property::ReceiveMaximum(receive_maximum)],
        ..hello("lamp", 0)
    }
}

fn puback(packet_id: u16) -> PacketV5 {
    PacketV5::PubAck(PubAckV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

fn pubrec(packet_id: u16, reason_code: ReasonCode) -> PacketV5 {
    PacketV5::PubRec(PubRecV5 {
        packet_id,
        reason_code,
        properties: vec![],
    })
}

fn pubcomp(packet_id: u16) -> PacketV5 {
    PacketV5::PubComp(PubCompV5 {
        packet_id,
        reason_code: ReasonCode::Success,
        properties: vec![],
    })
}

const NOTHING: [&str; 0] = [];

// ---- the Receive Maximum of the client ------------------------------------------------

#[test]
fn as_many_messages_are_under_way_as_the_client_takes_and_the_next_ones_wait_in_order() {
    let mut home = Home::with(lamp(3), AtLeastOnce);
    // Up to the limit each message is sent as it comes.
    assert_eq!(home.say(AtLeastOnce, "a"), ["#1 a"]);
    assert_eq!(home.say(AtLeastOnce, "b"), ["#2 b"]);
    assert_eq!(home.say(AtLeastOnce, "c"), ["#3 c"]);
    // From then on they wait.
    for payload in ["d", "e", "f"] {
        assert_eq!(home.say(AtLeastOnce, payload), NOTHING);
    }
    // Every acknowledgement frees one place, whichever message it is for.
    assert_eq!(home.answer(puback(2)), ["#4 d"]);
    assert_eq!(home.answer(puback(1)), ["#5 e"]);
    assert_eq!(home.answer(puback(5)), ["#6 f"]);
    // Nothing waits any more. The next message is sent at once again.
    assert_eq!(home.answer(puback(3)), NOTHING);
    assert_eq!(home.say(AtLeastOnce, "g"), ["#7 g"]);
    assert_eq!(home.say(AtLeastOnce, "h"), NOTHING);
}

#[test]
fn with_a_receive_maximum_of_1_one_message_follows_the_other() {
    let mut home = Home::with(lamp(1), ExactlyOnce);
    assert_eq!(home.say(AtLeastOnce, "a"), ["#1 a"]);
    assert_eq!(home.say(ExactlyOnce, "b"), NOTHING);
    assert_eq!(home.say(ExactlyOnce, "c"), NOTHING);
    assert_eq!(home.say(AtLeastOnce, "d"), NOTHING);

    assert_eq!(home.answer(puback(1)), ["#2 b"]);
    // A PUBREC does not free the place, the PUBCOMP does (5.0 §4.9).
    assert_eq!(home.answer(pubrec(2, ReasonCode::Success)), ["release #2"]);
    assert_eq!(home.answer(pubcomp(2)), ["#3 c"]);
    assert_eq!(home.answer(pubrec(3, ReasonCode::Success)), ["release #3"]);
    assert_eq!(home.answer(pubcomp(3)), ["#4 d"]);
    assert_eq!(home.answer(puback(4)), NOTHING);
}

/// 5.0 §4.9: the send quota is incremented "Each time a PUBREC packet is
/// received with a Return Code of 0x80 or greater." The message is
/// acknowledged with it (§4.4 `[MQTT-4.4.0-2]`), and there is no PUBREL,
/// which answers "a Reason Code value less than 0x80" (`[MQTT-4.3.3-4]`).
#[test]
fn a_message_the_client_refuses_makes_room_for_the_next_one() {
    let mut home = Home::with(lamp(1), ExactlyOnce);
    for payload in ["a", "b", "c"] {
        home.say(ExactlyOnce, payload);
    }
    assert_eq!(home.answer(pubrec(1, ReasonCode::QuotaExceeded)), ["#2 b"]);
    assert_eq!(
        home.answer(pubrec(2, ReasonCode::UnspecifiedError)),
        ["#3 c"]
    );
    // 0x10 is no refusal.
    assert_eq!(
        home.answer(pubrec(3, ReasonCode::NoMatchingSubscribers)),
        ["release #3"]
    );
    assert_eq!(home.say(ExactlyOnce, "d"), NOTHING);
    assert_eq!(home.answer(pubcomp(3)), ["#4 d"]);
}

/// `[MQTT-3.3.4-10]`: "The Server MUST NOT delay the sending of any packets
/// other than PUBLISH packets", and "It MAY continue to send PUBLISH packets
/// with `QoS` 0" (§4.9). It does.
#[test]
fn messages_at_qos_0_and_other_packets_do_not_wait() {
    let mut home = Home::with(lamp(1), ExactlyOnce);
    assert_eq!(home.say(AtLeastOnce, "a"), ["#1 a"]);
    assert_eq!(home.say(AtLeastOnce, "b"), NOTHING);
    assert_eq!(home.say(AtMostOnce, "now"), ["now"]);
    assert_eq!(home.answer(PacketV5::PingReq), ["PingResp"]);
    let granted = home.answer(subscribe("other", AtLeastOnce));
    assert!(
        granted.len() == 1 && granted[0].starts_with("SubAck"),
        "{granted:?}"
    );
    assert_eq!(home.answer(puback(1)), ["#2 b"]);
}

/// The quota is counted for each client by itself.
#[test]
fn a_client_that_does_not_acknowledge_holds_up_nobody_else() {
    let mut home = Home::with(lamp(1), AtLeastOnce);
    home.broker.connect(hello("plug", 0));
    home.broker.handle("plug", subscribe("t", AtLeastOnce));
    for number in 1..=50_u16 {
        let payload = number.to_string();
        let actions = home.publish(AtLeastOnce, &payload);
        assert_eq!(
            super::sent(&actions, "plug"),
            [format!("#{number} {number}")]
        );
        assert_eq!(
            super::sent(&actions, "lamp").len(),
            usize::from(number == 1)
        );
        assert_eq!(home.broker.handle("plug", puback(number)), []);
    }
}

#[test]
fn retained_messages_are_sent_as_the_client_takes_them() {
    let mut broker = broker();
    broker.connect(hello("sensor", 0));
    for number in 1..=5_u16 {
        let state = PublishV5 {
            retain: true,
            ..message(&format!("t/{number}"), AtLeastOnce, Some(number), "state")
        };
        broker.handle("sensor", PacketV5::Publish(state));
    }
    broker.connect(lamp(2));
    // The SUBACK, two messages, and the others one by one.
    let subscribed = broker.handle("lamp", subscribe("t/#", AtLeastOnce));
    assert_eq!(super::sent(&subscribed, "lamp").len(), 3);
    assert_eq!(
        super::sent(&subscribed, "lamp")[1..],
        ["#1 state", "#2 state"]
    );
    let mut topics = Vec::new();
    let mut packets = subscribed;
    for packet_id in 1..=5_u16 {
        packets.extend(broker.handle("lamp", puback(packet_id)));
    }
    for action in packets {
        if let Action::Send {
            packet: PacketV5::Publish(state),
            ..
        } = action
        {
            // 5.0 §3.3.1.3: RETAIN 1, however long it has waited.
            assert!(state.retain);
            topics.push(state.topic);
        }
    }
    topics.sort();
    assert_eq!(topics, ["t/1", "t/2", "t/3", "t/4", "t/5"]);
}

/// 5.0 §4.9: "The send quota is not incremented if it is already equal to the
/// initial send quota."
#[test]
fn an_acknowledgement_of_nothing_frees_nothing_and_takes_nothing() {
    let mut home = Home::with(lamp(2), ExactlyOnce);
    // Nothing is under way yet.
    assert_eq!(home.answer(puback(1)), NOTHING);
    assert_eq!(home.answer(pubcomp(1)), NOTHING);
    // An identifier the broker has not given out: answered as before, and it
    // takes neither a place nor the identifier.
    for packet_id in 1..=9 {
        assert_eq!(
            home.answer(pubrec(packet_id, ReasonCode::Success)),
            [format!("release #{packet_id}")]
        );
    }
    assert_eq!(home.say(ExactlyOnce, "a"), ["#1 a"]);
    assert_eq!(home.say(ExactlyOnce, "b"), ["#2 b"]);
    assert_eq!(home.say(ExactlyOnce, "c"), NOTHING);
    assert_eq!(home.say(ExactlyOnce, "d"), NOTHING);

    // A PUBCOMP before the PUBREC is not the end of the exchange.
    assert_eq!(home.answer(pubcomp(1)), NOTHING);
    assert_eq!(home.answer(pubrec(1, ReasonCode::Success)), ["release #1"]);
    // A PUBREC that is repeated is answered again.
    assert_eq!(home.answer(pubrec(1, ReasonCode::Success)), ["release #1"]);
    assert_eq!(home.answer(pubcomp(1)), ["#3 c"]);
    // The second PUBCOMP is for nothing that is under way.
    assert_eq!(home.answer(pubcomp(1)), NOTHING);
}

/// 5.0 §3.1.2.11.3: "It is a Protocol Error to include the Receive Maximum
/// value more than once or for it to have the value 0." The server closes the
/// network connection then, after a CONNACK that says why (§4.13.1
/// `[MQTT-4.13.1-1]`).
#[test]
fn a_receive_maximum_of_0_is_refused_as_a_protocol_error() {
    let refused = |reason_code: ReasonCode| {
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
    };
    let mut broker = broker();
    broker.connect(lamp(1));
    broker.handle("lamp", subscribe("t", AtMostOnce));
    assert_eq!(broker.connect(lamp(0)), refused(ReasonCode::ProtocolError));
    // The client that has the identifier is not taken over.
    assert_eq!(broker.session_count(), 1);
    assert_eq!(
        broker.handle(
            "lamp",
            PacketV5::Publish(message("t", AtMostOnce, None, "1"))
        ),
        [send(
            "lamp",
            PacketV5::Publish(message("t", AtMostOnce, None, "1"))
        )]
    );

    // Who may not sign in is told that, as always.
    let mut auth = open_auth();
    auth.set_anonymous(false);
    let mut broker = Broker::new(BrokerConfig::default(), auth);
    assert_eq!(
        broker.connect(lamp(0)),
        refused(ReasonCode::BadUserNameOrPassword)
    );
    assert_eq!(broker.session_count(), 0);
}

// ---- the limit of the broker's own ----------------------------------------------------

/// How many of 300 messages are sent to a client that acknowledges none.
fn sent_without_an_acknowledgement(lamp: ConnectV5, qos: QoS) -> usize {
    let mut home = Home::with(lamp, qos);
    (1..=300)
        .map(|number| home.say(qos, &number.to_string()).len())
        .sum()
}

#[test]
fn the_smaller_one_of_the_two_limits_counts() {
    for qos in [AtLeastOnce, ExactlyOnce] {
        // Without the property, as in 3.1.1 always, the client sets no limit.
        assert_eq!(
            sent_without_an_acknowledgement(hello("lamp", 0), qos),
            OWN_LIMIT
        );
        for (receive_maximum, sent) in [
            (1, 1),
            (99, 99),
            (100, OWN_LIMIT),
            (101, OWN_LIMIT),
            (u16::MAX, OWN_LIMIT),
        ] {
            assert_eq!(
                sent_without_an_acknowledgement(lamp(receive_maximum), qos),
                sent,
                "Receive Maximum {receive_maximum}"
            );
        }
    }
}

#[test]
fn the_limit_of_the_broker_can_be_set() {
    // 0 would be no message at all. It is taken as 1.
    for (max_in_flight, sent) in [(5, 5), (1, 1), (0, 1)] {
        let mut home = Home::with(hello("lamp", 0), AtLeastOnce);
        home.broker
            .set_session_limits(SessionLimits { max_in_flight });
        // For the connection that is there it stays as it was.
        let payloads: Vec<String> = (1..=300).map(|number| number.to_string()).collect();
        let before: usize = payloads
            .iter()
            .map(|payload| home.say(AtLeastOnce, payload).len())
            .sum();
        assert_eq!(before, OWN_LIMIT);

        home.broker.connect(hello("lamp", 0));
        home.broker.handle("lamp", subscribe("t", AtLeastOnce));
        let after: usize = payloads
            .iter()
            .map(|payload| home.say(AtLeastOnce, payload).len())
            .sum();
        assert_eq!(after, sent, "{max_in_flight}");
    }
    assert_eq!(broker().session_limits(), SessionLimits::DEFAULT);
    assert_eq!(usize::from(DEFAULT_MAX_IN_FLIGHT), OWN_LIMIT);
}

// ---- more messages than there are packet identifiers ------------------------------------

/// 65 535 packet identifiers, and more messages than that.
const MANY: u32 = 70_000;

#[test]
fn identifiers_are_used_again_when_a_client_acknowledges_everything() -> super::TestResult {
    let mut home = Home::with(hello("lamp", 0), AtLeastOnce);
    let mut expected = 0_u16;
    for number in 1..=MANY {
        // 5.0 §2.2.1: non-zero, and unused; the one after 65 535 is 1.
        expected = expected.checked_add(1).unwrap_or(1);
        let sent = home.say(AtLeastOnce, &number.to_string());
        assert_eq!(sent, [format!("#{expected} {number}")]);
        assert_eq!(home.answer(puback(expected)), NOTHING);
    }
    assert_eq!(expected, u16::try_from(MANY - 65_535)?);
    Ok(())
}

#[test]
fn a_client_that_acknowledges_nothing_does_not_hold_up_the_others() {
    let mut home = Home::with(hello("lamp", 0), AtLeastOnce);
    home.broker.connect(hello("plug", 0));
    home.broker.handle("plug", subscribe("t", ExactlyOnce));
    let mut silent = 0;
    for number in 1..=MANY {
        let actions = home.publish(AtLeastOnce, "x");
        silent += super::sent(&actions, "lamp").len();
        for action in actions {
            if let Action::Send {
                packet:
                    PacketV5::Publish(PublishV5 {
                        packet_id: Some(packet_id),
                        ..
                    }),
                client_id,
            } = action
            {
                if client_id == "plug" {
                    assert_eq!(
                        home.broker.handle("plug", puback(packet_id)),
                        [],
                        "{number}"
                    );
                }
            }
        }
    }
    assert_eq!(silent, OWN_LIMIT);
    // It is served as before, too.
    assert_eq!(home.answer(PacketV5::PingReq), ["PingResp"]);
    let next = home.answer(puback(1));
    assert_eq!(next.len(), 1, "{next:?}");
    assert_eq!(
        home.broker.connect(hello("late", 0)),
        [connack("late", false, vec![])]
    );
}

// SPDX-License-Identifier: Apache-2.0
//! What a client is sent when it comes back to its session.
//!
//! 5.0 §4.4 `[MQTT-4.4.0-1]`: "When a Client reconnects with Clean Start set to
//! 0 and a session is present, both the Client and Server MUST resend any
//! unacknowledged PUBLISH packets (where `QoS` > 0) and PUBREL packets using
//! their original Packet Identifiers. This is the only circumstance where a
//! Client or Server is REQUIRED to resend messages. Clients and Servers MUST
//! NOT resend messages at any other time". 3.1.1 §4.4 says it for
//! `CleanSession` 0. The order is that of the first time (§4.6). Then comes
//! what has waited, and all of it as the client takes it (§4.9).

use super::{Home, connack, hello, message, puback, pubcomp, pubrec, send, sent, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::Action;
use cave_home_mqtt::packet::QoS::{self, AtLeastOnce, AtMostOnce, ExactlyOnce};
use cave_home_mqtt::v5::packet::{ConnectV5, PacketV5, PubAckV5, PublishV5, Will};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::collections::{HashSet, VecDeque};

const NOTHING: [&str; 0] = [];

/// The CONNECT of "lamp" for a session that lasts an hour, on a connection
/// where it takes this many messages at a time.
fn lamp(receive_maximum: u16) -> ConnectV5 {
    let mut lamp = hello("lamp", 3600);
    lamp.properties
        .push(Property::ReceiveMaximum(receive_maximum));
    lamp
}

/// The connection of the lamp is lost, and it comes back with `lamp`. What it
/// is sent behind the CONNACK, which says that the session is there.
fn come_back(home: &mut Home, lamp: ConnectV5) -> Vec<String> {
    home.broker.network_disconnect("lamp");
    let actions = home.broker.connect(lamp);
    assert_eq!(
        actions.first(),
        Some(&connack("lamp", true, vec![])),
        "the CONNACK is the first packet"
    );
    sent(&actions[1..], "lamp")
}

#[test]
fn what_was_not_acknowledged_comes_again_and_then_what_has_waited() {
    let mut home = Home::with(lamp(u16::MAX), ExactlyOnce);
    home.say(AtLeastOnce, "a");
    home.say(ExactlyOnce, "b");
    home.say(AtLeastOnce, "c");
    home.say(ExactlyOnce, "d");
    assert_eq!(home.answer(puback(3)), NOTHING);

    home.broker.network_disconnect("lamp");
    for payload in ["e", "f"] {
        assert_eq!(home.say(AtLeastOnce, payload), NOTHING);
    }
    // QoS 0 is not kept for a client that is away.
    assert_eq!(home.say(AtMostOnce, "gone"), NOTHING);
    assert_eq!(
        come_back(&mut home, lamp(u16::MAX)),
        ["#1 a again", "#2 b again", "#4 d again", "#5 e", "#6 f"]
    );
    // They are the same messages as before to the broker, too.
    for packet_id in [1, 5, 6] {
        assert_eq!(home.answer(puback(packet_id)), NOTHING);
    }
    assert_eq!(home.answer(pubrec(2, ReasonCode::Success)), ["release #2"]);
    assert_eq!(home.answer(pubcomp(2)), NOTHING);
    assert_eq!(come_back(&mut home, lamp(u16::MAX)), ["#4 d again"]);
}

#[test]
fn only_the_dup_flag_tells_the_second_time_from_the_first() {
    let mut home = Home::with(hello("lamp", 3600), ExactlyOnce);
    let state = PublishV5 {
        retain: true,
        properties: vec![
            Property::ContentType("text/plain".to_owned()),
            Property::UserProperty("a".to_owned(), "b".to_owned()),
        ],
        ..message("t", ExactlyOnce, Some(9), "on")
    };
    home.broker.connect(hello("sensor", 0));
    home.broker
        .handle("sensor", PacketV5::Publish(state.clone()));
    home.broker.handle("lamp", subscribe("t", AtLeastOnce));
    home.broker.network_disconnect("lamp");
    // The live message, and the retained one that came with the second
    // subscription, whose RETAIN flag it keeps (5.0 §3.3.1.3).
    let live = PublishV5 {
        retain: false,
        dup: true,
        packet_id: Some(1),
        ..state.clone()
    };
    let retained = PublishV5 {
        qos: AtLeastOnce,
        dup: true,
        packet_id: Some(2),
        ..state
    };
    assert_eq!(
        home.broker.connect(hello("lamp", 3600)),
        [
            connack("lamp", true, vec![]),
            send("lamp", PacketV5::Publish(live)),
            send("lamp", PacketV5::Publish(retained)),
        ]
    );
}

/// 5.0 §4.3.3 `[MQTT-4.3.3-6]`: the sender "MUST NOT re-send the PUBLISH once
/// it has sent the corresponding PUBREL packet." The PUBREL packets keep the
/// order of the PUBREC packets (§4.6 `[MQTT-4.6.0-4]`).
#[test]
fn of_a_message_that_has_been_received_the_pubrel_comes_again() {
    let mut home = Home::with(lamp(u16::MAX), ExactlyOnce);
    for payload in ["a", "b", "c", "d"] {
        home.say(ExactlyOnce, payload);
    }
    for packet_id in [3, 1] {
        home.answer(pubrec(packet_id, ReasonCode::Success));
    }
    assert_eq!(
        come_back(&mut home, lamp(u16::MAX)),
        ["release #3", "release #1", "#2 b again", "#4 d again"]
    );
    assert_eq!(home.answer(pubcomp(1)), NOTHING);
    assert_eq!(
        come_back(&mut home, lamp(u16::MAX)),
        ["release #3", "#2 b again", "#4 d again"]
    );
}

/// 5.0 §4.9: "The send quota and Receive Maximum value are not preserved
/// across Network Connections".
#[test]
fn it_comes_again_as_the_client_takes_it_on_the_new_connection() {
    let mut home = Home::with(lamp(4), AtLeastOnce);
    for payload in ["a", "b", "c", "d", "e", "f"] {
        home.say(AtLeastOnce, payload);
    }
    assert_eq!(come_back(&mut home, lamp(2)), ["#1 a again", "#2 b again"]);
    // An acknowledgement for a message that has not been sent on this
    // connection yet ends that message. It frees no place.
    assert_eq!(home.answer(puback(3)), NOTHING);
    assert_eq!(home.answer(puback(1)), ["#4 d again"]);
    // What was sent on this connection comes again on the next one, and so
    // does what was not.
    assert_eq!(come_back(&mut home, lamp(1)), ["#2 b again"]);
    assert_eq!(home.answer(puback(2)), ["#4 d again"]);
    // Then the messages that have never been sent, under identifiers of
    // their own.
    assert_eq!(home.answer(puback(4)), ["#5 e"]);
    assert_eq!(home.answer(puback(5)), ["#6 f"]);
    assert_eq!(home.say(AtLeastOnce, "g"), NOTHING);
    // And with more places again all at once.
    assert_eq!(come_back(&mut home, lamp(4)), ["#6 f again", "#7 g"]);
}

/// A message has its place until the PUBCOMP, also on the next connection. The
/// PUBREL is not held back (`[MQTT-3.3.4-10]`).
#[test]
fn the_pubrel_packets_come_at_once_and_keep_the_places_of_their_messages() {
    let mut home = Home::with(lamp(3), ExactlyOnce);
    for payload in ["a", "b", "c", "d"] {
        home.say(ExactlyOnce, payload);
    }
    for packet_id in [1, 2] {
        home.answer(pubrec(packet_id, ReasonCode::Success));
    }
    assert_eq!(come_back(&mut home, lamp(1)), ["release #1", "release #2"]);
    assert_eq!(home.answer(pubcomp(1)), NOTHING);
    assert_eq!(home.answer(pubcomp(2)), ["#3 c again"]);
    assert_eq!(home.answer(pubrec(3, ReasonCode::Success)), ["release #3"]);
    assert_eq!(home.answer(pubcomp(3)), ["#4 d"]);
}

/// 5.0 §4.4 `[MQTT-4.4.0-2]`: "If PUBACK or PUBREC is received containing a
/// Reason Code of 0x80 or greater the corresponding PUBLISH packet is treated
/// as acknowledged, and MUST NOT be retransmitted".
#[test]
fn what_the_client_has_refused_does_not_come_again() {
    let mut home = Home::with(lamp(u16::MAX), ExactlyOnce);
    home.say(AtLeastOnce, "a");
    home.say(ExactlyOnce, "b");
    home.say(ExactlyOnce, "c");
    let refused = PacketV5::PubAck(PubAckV5 {
        packet_id: 1,
        reason_code: ReasonCode::QuotaExceeded,
        properties: vec![],
    });
    assert_eq!(home.answer(refused), NOTHING);
    assert_eq!(
        home.answer(pubrec(2, ReasonCode::PayloadFormatInvalid)),
        NOTHING
    );
    assert_eq!(come_back(&mut home, lamp(u16::MAX)), ["#3 c again"]);
}

/// The session continues on the connection that takes it over (5.0 §3.1.4).
#[test]
fn a_connection_that_takes_the_session_over_is_sent_the_same() {
    let mut home = Home::with(lamp(2), AtLeastOnce);
    for payload in ["a", "b", "c"] {
        home.say(AtLeastOnce, payload);
    }
    let actions = home.broker.connect(lamp(2));
    assert_eq!(
        actions[..2],
        [
            Action::Drop {
                client_id: "lamp".to_owned(),
                reason: ReasonCode::SessionTakenOver
            },
            connack("lamp", true, vec![])
        ]
    );
    assert_eq!(sent(&actions[2..], "lamp"), ["#1 a again", "#2 b again"]);
    assert_eq!(home.answer(puback(1)), ["#3 c"]);
}

/// The Will of the connection that is taken over is the newest message of
/// all. It comes last.
#[test]
fn the_will_of_the_old_connection_comes_behind_what_has_waited() {
    let with_a_will = || ConnectV5 {
        will: Some(Will {
            topic: "t".to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: false,
            properties: vec![],
        }),
        ..lamp(2)
    };
    let mut home = Home::with(with_a_will(), AtLeastOnce);
    for payload in ["a", "b", "c"] {
        home.say(AtLeastOnce, payload);
    }
    let taken_over = home.broker.connect(lamp(3));
    assert_eq!(
        sent(&taken_over[2..], "lamp"),
        ["#1 a again", "#2 b again", "#3 c"]
    );
    assert_eq!(home.answer(puback(1)), ["#4 gone"]);
}

/// When the connection is lost and nobody takes the session over, the Will is
/// a message for a client that is away. It has not been sent yet.
#[test]
fn the_will_of_a_lost_connection_waits_for_the_client_like_any_other_message() {
    let last_words = ConnectV5 {
        will: Some(Will {
            topic: "t".to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: false,
            properties: vec![],
        }),
        ..lamp(u16::MAX)
    };
    let mut home = Home::with(last_words, AtLeastOnce);
    home.say(AtLeastOnce, "a");
    assert_eq!(home.broker.network_disconnect("lamp"), []);
    let returned = home.broker.connect(lamp(u16::MAX));
    assert_eq!(sent(&returned[1..], "lamp"), ["#1 a again", "#2 gone"]);
}

/// As long as the connection lasts nothing is sent twice, whatever happens.
#[test]
fn nothing_comes_again_while_the_client_is_connected() {
    let mut home = Home::with(lamp(3), ExactlyOnce);
    for payload in ["a", "b", "c", "d", "e"] {
        home.say(ExactlyOnce, payload);
    }
    let mut packets = vec![PacketV5::PingReq, subscribe("other", AtLeastOnce)];
    packets.extend([2, 9].map(puback));
    packets.extend([1, 2].map(|id| pubrec(id, ReasonCode::Success)));
    packets.extend([1, 1, 3].map(pubcomp));
    for packet in packets {
        let sent = home.answer(packet);
        assert!(
            !sent.iter().any(|packet| packet.ends_with("again")),
            "{sent:?}"
        );
    }
}

/// A Topic Alias lasts as long as the network connection it was made on (5.0
/// §3.3.2.3.4 `[MQTT-3.3.2-7]`), and a Subscription Identifier belongs to the
/// subscription of the receiver (§3.3.4 `[MQTT-3.3.4-6]`). A client that is
/// sent one it does not know closes the connection, and what has not been
/// acknowledged would come again each time it returns.
#[test]
fn what_belongs_to_the_publishers_connection_is_not_kept_with_the_message() {
    let mut home = Home::with(hello("lamp", 3600), AtLeastOnce);
    let unit = Property::UserProperty("unit".to_owned(), "°C".to_owned());
    let reading = PublishV5 {
        properties: vec![
            Property::TopicAlias(4),
            unit.clone(),
            Property::SubscriptionIdentifier(7),
        ],
        ..message("t", AtLeastOnce, None, "21.5")
    };
    let received = PublishV5 {
        properties: vec![unit],
        packet_id: Some(1),
        ..reading.clone()
    };
    let routed = home.broker.publish_local(super::HUB, &reading);
    assert_eq!(
        routed,
        Ok((1, vec![send("lamp", PacketV5::Publish(received))]))
    );
}

// ---- all of it together -------------------------------------------------------------------

/// A client that keeps the rules of 5.0 §4.3 on its side, over any number of
/// connections.
#[derive(Default)]
struct Receiver {
    /// What is on its way to the client on this connection.
    arriving: VecDeque<PacketV5>,
    /// The answers of the client that are on their way to the broker.
    answers: VecDeque<PacketV5>,
    /// The messages at `QoS` 2 it has received and that are not released.
    unreleased: HashSet<u16>,
    /// The messages it has taken, at each `QoS`.
    taken: Vec<(QoS, u32)>,
}

impl Receiver {
    fn sent(&mut self, actions: Vec<Action>) {
        self.arriving
            .extend(actions.into_iter().filter_map(|action| match action {
                Action::Send { client_id, packet } if client_id == "lamp" => Some(packet),
                _ => None,
            }));
    }

    /// The client receives the next packet and answers it.
    fn receive(&mut self) -> super::TestResult {
        let answer = match self.arriving.pop_front() {
            Some(PacketV5::Publish(message)) => {
                let packet_id = message.packet_id.ok_or("no packet identifier")?;
                let number = std::str::from_utf8(&message.payload)?.parse()?;
                if message.qos == AtLeastOnce {
                    self.taken.push((AtLeastOnce, number));
                    puback(packet_id)
                } else {
                    if self.unreleased.insert(packet_id) {
                        self.taken.push((ExactlyOnce, number));
                    }
                    pubrec(packet_id, ReasonCode::Success)
                }
            }
            Some(PacketV5::PubRel(release)) => {
                self.unreleased.remove(&release.packet_id);
                pubcomp(release.packet_id)
            }
            _ => return Ok(()),
        };
        self.answers.push_back(answer);
        Ok(())
    }

    /// The connection breaks, and everything that is on it is lost.
    fn lose_the_connection(&mut self) {
        self.arriving.clear();
        self.answers.clear();
    }

    /// How many PUBLISH packets have been sent on this connection for which
    /// the broker has no PUBACK, PUBREC or PUBCOMP yet.
    fn unacknowledged(&self) -> usize {
        let on_their_way = self.arriving.iter().chain(&self.answers);
        on_their_way
            .filter(|packet| {
                matches!(
                    packet,
                    PacketV5::Publish(_) | PacketV5::PubAck(_) | PacketV5::PubRec(_)
                )
            })
            .count()
    }
}

/// 30 000 steps in an order that is mixed up and always the same: messages at
/// both levels, a client that is slow, and a connection that breaks again and
/// again with whatever is on it, each time followed by one with another
/// Receive Maximum.
#[test]
fn every_message_arrives_and_at_qos_2_only_once_however_often_the_connection_breaks()
-> super::TestResult {
    let mut home = Home::with(lamp(3), ExactlyOnce);
    let mut client = Receiver::default();
    let mut places = 3;
    let mut published = Vec::new();
    let mut state: u64 = 2026;
    for step in 0..30_000 {
        // Knuth's MMIX generator; the high bits are the good ones.
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        match (state >> 40) % 32 {
            0 => {
                client.lose_the_connection();
                home.broker.network_disconnect("lamp");
                places = 1 + (state >> 50) % 4;
                client.sent(home.broker.connect(lamp(u16::try_from(places)?)));
            }
            // Nothing new in the last third: everything arrives in the end.
            1..=6 if step < 20_000 => {
                let qos = [AtLeastOnce, ExactlyOnce][usize::from((state >> 50) % 2 == 0)];
                let number = u32::try_from(published.len())?;
                published.push((qos, number));
                client.sent(home.publish(qos, &number.to_string()));
            }
            7..=18 => client.receive()?,
            _ => {
                if let Some(answer) = client.answers.pop_front() {
                    client.sent(home.broker.handle("lamp", answer));
                }
            }
        }
        assert!(client.unacknowledged() <= usize::try_from(places)?);
    }

    assert!(published.len() > 3000, "{} messages", published.len());
    let at = |wanted: QoS, messages: &[(QoS, u32)]| -> Vec<u32> {
        messages
            .iter()
            .filter(|(qos, _)| *qos == wanted)
            .map(|(_, number)| *number)
            .collect()
    };
    // At QoS 2 every message once and in order, at QoS 1 every message at
    // least once, and in order when it came first.
    assert_eq!(at(ExactlyOnce, &client.taken), at(ExactlyOnce, &published));
    let mut taken = at(AtLeastOnce, &client.taken);
    let all = taken.len();
    let mut seen = HashSet::new();
    taken.retain(|number| seen.insert(*number));
    assert_eq!(taken, at(AtLeastOnce, &published));
    // Some of them did come more than once.
    assert!(all > taken.len() + 100, "{all} of {}", taken.len());
    Ok(())
}

// ---- large messages ---------------------------------------------------------------------

/// 1 MiB, the payload of every message here.
static MEBIBYTE: [u8; 1024 * 1024] = [0x5a; 1024 * 1024];

fn large() -> PublishV5 {
    PublishV5 {
        payload: Bytes::from_static(&MEBIBYTE),
        ..message("t", AtLeastOnce, None, "")
    }
}

/// How many PUBLISH packets are among `actions`, and how many with DUP 1.
fn count(actions: &[Action]) -> (usize, usize) {
    let publishes = actions.iter().filter_map(|action| match action {
        Action::Send {
            packet: PacketV5::Publish(message),
            ..
        } => Some(message.dup),
        _ => None,
    });
    publishes.fold((0, 0), |(all, again), dup| {
        (all + 1, again + usize::from(dup))
    })
}

/// What is under way comes again all at once when the client comes back, and
/// has to fit into the queue of its connection then, which is limited to 16
/// MiB. So 8 MiB are under way at most, however many places there are: seven
/// messages of 1 MiB with what they take besides.
#[test]
fn large_messages_are_under_way_up_to_8_mib() {
    let mut home = Home::with(hello("lamp", 3600), AtLeastOnce);
    let mut under_way = 0;
    for _ in 0..12 {
        let routed = home.broker.publish_local(super::HUB, &large());
        under_way += routed.map_or(0, |(_, actions)| count(&actions).0);
    }
    assert_eq!(under_way, 7);
    assert_eq!(count(&home.broker.handle("lamp", puback(1))), (1, 0));

    home.broker.network_disconnect("lamp");
    assert_eq!(count(&home.broker.connect(hello("lamp", 3600))), (7, 7));
    for packet_id in 2..=5 {
        assert_eq!(
            count(&home.broker.handle("lamp", puback(packet_id))),
            (1, 0)
        );
    }
    assert_eq!(home.answer(puback(6)), NOTHING);
}

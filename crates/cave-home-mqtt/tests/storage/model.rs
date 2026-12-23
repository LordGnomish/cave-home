// SPDX-License-Identifier: Apache-2.0
//! Whatever happens, in an order that is mixed up and always the same: what is
//! on disk is what the broker knows.

use super::{
    GOODBYE, Home, SECOND, TestResult, at, for_seconds, hello, kept_on, message, puback, pubcomp,
    pubrec, pubrel, sent, state, subscribe, unsubscribe, with_will,
};
use cave_home_mqtt::broker::Action;
use cave_home_mqtt::broker::kept::Kept;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::PacketV5;
use std::collections::BTreeSet;

/// Knuth's MMIX generator; the high bits are the good ones.
struct Dice(u64);

impl Dice {
    const fn below(&mut self, below: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % below
    }

    fn one_of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        let place = self.below(list.len() as u64);
        list[usize::try_from(place).unwrap_or(0)]
    }
}

const CLIENTS: [&str; 4] = ["a", "b", "ab", "b\u{5}"];
const TOPICS: [&str; 5] = ["x", "x/1", "x/2", "y", "y/ä"];

/// One thing happens. Returns what the broker wants done.
fn step(home: &mut Home, dice: &mut Dice, open: &mut Vec<(String, PacketV5)>) -> Vec<Action> {
    let client = dice.one_of(&CLIENTS);
    let packet_id = u16::try_from(dice.below(5)).unwrap_or(0) + 1;
    let topic = dice.one_of(&TOPICS);
    let payload = dice.below(1000).to_string();
    match dice.below(20) {
        0..=2 => {
            let expiry = [0, 5, 60, u32::MAX][usize::try_from(dice.below(4)).unwrap_or(0)];
            let mut connect = hello(client, expiry);
            connect.clean_start = dice.below(5) == 0;
            if dice.below(2) == 0 {
                let delay = u32::try_from(dice.below(3) * 4).unwrap_or(0);
                connect = with_will(connect, topic, delay);
            }
            home.broker.connect(connect)
        }
        3 => home.broker.network_disconnect(client),
        4 => {
            home.broker.handle(client, GOODBYE);
            home.broker.network_disconnect(client)
        }
        5 | 6 => {
            let filter = dice.one_of(&["#", "x/+", "y/#", "x"]);
            home.broker
                .handle(client, subscribe(filter, QoS::ExactlyOnce))
        }
        7 => home.broker.handle(client, unsubscribe("#")),
        8 => home.broker.handle(client, pubrel(packet_id)),
        // What was sent is acknowledged, one step or both.
        9..=11 if !open.is_empty() => {
            let place = usize::try_from(dice.below(open.len() as u64)).unwrap_or(0);
            let (client, packet) = open.remove(place);
            home.broker.handle(&client, packet)
        }
        12 => home.wait(SECOND * u32::try_from(dice.below(9)).unwrap_or(1)),
        13 => home.publish("hub", state(topic, "")),
        14 => home.publish("hub", for_seconds(7, state(topic, &payload))),
        15 => home.publish("hub", state(topic, &payload)),
        16 => {
            let press = at(QoS::ExactlyOnce, packet_id, message(topic, &payload));
            home.publish(client, press)
        }
        17 => home.publish(
            "hub",
            for_seconds(7, at(QoS::AtLeastOnce, 1, message(topic, "7"))),
        ),
        _ => home.publish("hub", at(QoS::ExactlyOnce, 1, message(topic, &payload))),
    }
}

/// `kept` without the Message Expiry Intervals. They say what was left when a
/// message was sent, and are not written again for that. Since when a message has
/// expired is of no account at `now` either.
fn as_published(mut kept: Kept, now: u64) -> Kept {
    let messages = kept.clients.values_mut();
    for message in messages.flat_map(|client| client.messages.values_mut()) {
        message.message.properties.clear();
        message.expires = message.expires.map(|date| date.max(now));
    }
    kept
}

#[test]
fn what_is_on_disk_is_what_the_broker_knows() -> TestResult {
    let mut dice = Dice(2026);
    let mut home = Home::new()?;
    let mut limits = home.broker.session_limits();
    limits.max_waiting_messages = 6;
    limits.max_in_flight = 3;
    let mut open: Vec<(String, PacketV5)> = Vec::new();
    let mut seen = BTreeSet::new();
    let (mut gone_on, mut fallen_short) = (0, 0);
    home.connect("hub", 0);
    for number in 0..20_000 {
        home.broker.set_session_limits(limits);
        let actions = step(&mut home, &mut dice, &mut open);
        for client in CLIENTS {
            for packet in sent(&actions, client) {
                let answer = match packet {
                    PacketV5::Publish(message) => match (message.qos, message.packet_id) {
                        (QoS::AtLeastOnce, Some(id)) => puback(id),
                        (QoS::ExactlyOnce, Some(id)) => pubrec(id),
                        _ => continue,
                    },
                    PacketV5::PubRel(release) => pubcomp(release.packet_id),
                    _ => continue,
                };
                open.push((client.to_owned(), answer));
            }
        }
        if dice.below(6) != 0 {
            continue;
        }
        if dice.below(50) == 0 {
            home.disk.break_down(true);
            // Unless there is nothing to be written.
            assert!(!home.save().unwrap_or(false));
            home.disk.break_down(false);
        }
        // Something else takes the room for a new file, and the calendar is set, for
        // which one is begun: the old one goes on.
        if dice.below(50) == 0 {
            let before = home.disk.file();
            let room = before.len() * usize::try_from(dice.below(50))? / 100;
            home.disk.contents().capacity = Some(before.len() + room);
            home.clock.calendar += 3_600_000;
            if home.save().is_err() {
                fallen_short += 1;
            } else if home.disk.file().starts_with(&before) {
                gone_on += 1;
            }
            home.disk.contents().capacity = None;
        }
        home.save()?;
        let kept = as_published(kept_on(home.disk.clone())?, home.clock.calendar);
        let known = as_published(home.known(), home.clock.calendar);
        assert_eq!(kept.retained, known.retained, "step {number}");
        assert_eq!(kept.wills, known.wills, "step {number}");
        assert_eq!(kept.clients, known.clients, "step {number}");
        seen.insert((kept.retained.len(), kept.clients.len(), kept.wills.len()));
        if dice.below(100) == 0 {
            open.clear();
            home = if dice.below(2) == 0 {
                home.restart(&["hub", "a", "b", "ab", "b\u{5}"], SECOND)?
            } else {
                home.power_cut(SECOND)?
            };
            home.connect("hub", 0);
        }
    }
    // That was enough for what has changed, and at other times it was not.
    assert!(
        gone_on > 10 && fallen_short > 10,
        "{gone_on} {fallen_short}"
    );
    // There was a lot of it.
    assert!(seen.len() > 50, "{seen:?}");
    Ok(())
}

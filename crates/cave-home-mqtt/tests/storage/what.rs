// SPDX-License-Identifier: Apache-2.0
//! What is there again after a restart.

use super::{
    GOODBYE, Home, SECOND, TestResult, at, broker, exchanges, for_seconds, hello, message, puback,
    pubcomp, published, pubrec, pubrel, sent, session_present, state, subscribe, unsubscribe,
    with_will,
};
use cave_home_mqtt::broker::Action;
use cave_home_mqtt::broker::kept::{Clock, Kept};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::{PacketV5, PubCompV5, PublishV5};
use cave_home_mqtt::v5::property::Property;
use std::time::Instant;

/// Every restart in two ways: the server is stopped, or the power fails right
/// after something was saved.
const STOPPED: [bool; 2] = [true, false];

/// So much further on the packet identifiers for a client begin after a start.
const LATER: u16 = 40_503;

/// The home goes away with `connected` and is back a second later.
fn again(mut home: Home, stopped: bool, connected: &[&str]) -> TestResult<Home> {
    if stopped {
        home.restart(connected, SECOND)
    } else {
        home.save()?;
        home.power_cut(SECOND)
    }
}

#[test]
fn a_broker_nobody_keeps_does_not_remember_what_changes() {
    let mut broker = broker();
    let clock = Clock::at(Instant::now(), std::time::SystemTime::now());
    broker.connect(hello("lamp", 60));
    broker.handle("lamp", PacketV5::Publish(state("lamp", "on")));
    assert_eq!(broker.take_pressing(), None);
    let changes = broker.take_changes(&clock, true);
    assert!(changes.complete);
    assert_eq!(changes.list, []);
}

#[test]
fn the_last_word_of_every_topic_is_there_with_its_properties() -> TestResult {
    for stopped in STOPPED {
        let mut home = Home::new()?;
        home.connect("meter", 0);
        let full = PublishV5 {
            properties: vec![
                Property::PayloadFormatIndicator(1),
                Property::ContentType("text/plain".to_owned()),
                Property::ResponseTopic("answer/hier".to_owned()),
                Property::CorrelationData(vec![0, 1, 255].into()),
                Property::UserProperty("place".to_owned(), "Küche".to_owned()),
                Property::UserProperty("place".to_owned(), "links".to_owned()),
            ],
            ..at(QoS::ExactlyOnce, 1, state("meter/küche", "21.5"))
        };
        for payload in ["old", "older"] {
            home.publish("meter", state("meter/power", payload));
            home.save()?;
        }
        home.publish("meter", full.clone());
        home.publish("meter", state("meter/power", "on"));
        home.publish("meter", state("meter/gone", "1"));
        home.save()?;
        home.publish("meter", state("meter/gone", ""));
        home.publish("meter", message("meter/not-retained", "1"));

        let mut home = again(home, stopped, &["meter"])?;
        let expected = PublishV5 {
            qos: QoS::AtMostOnce,
            packet_id: None,
            ..full
        };
        let retained = home.retained("#");
        assert_eq!(retained, [expected, state("meter/power", "on")]);
        // The QoS is there as well.
        home.connect("panel", 0);
        let actions = home
            .broker
            .handle("panel", subscribe("meter/küche", QoS::ExactlyOnce));
        assert_eq!(published(&actions, "panel")[0].qos, QoS::ExactlyOnce);
    }
    Ok(())
}

#[test]
fn a_device_that_slept_is_sent_what_it_has_missed() -> TestResult {
    for stopped in STOPPED {
        let mut home = Home::new()?;
        home.connect("valve", 3600);
        home.broker
            .handle("valve", subscribe("valve/#", QoS::ExactlyOnce));
        home.broker.handle("valve", GOODBYE);
        home.broker.network_disconnect("valve");
        home.connect("hub", 0);
        for (packet_id, payload) in [(1, "open"), (2, "half"), (3, "shut")] {
            let command = message("valve/set", payload);
            let command = match packet_id {
                2 => at(QoS::ExactlyOnce, packet_id, command),
                _ => at(QoS::AtLeastOnce, packet_id, command),
            };
            home.publish("hub", command);
        }
        let mut home = again(home, stopped, &["hub"])?;
        // It is still subscribed.
        home.connect("hub", 0);
        home.publish("hub", at(QoS::AtLeastOnce, 1, message("valve/set", "open")));
        let actions = home.connect("valve", 3600);
        assert_eq!(session_present(&actions, "valve"), Some(true));
        let messages = published(&actions, "valve");
        // Further on: whether an identifier had been given out in the meantime,
        // nobody knows.
        let first = LATER;
        assert_eq!(
            exchanges(&messages),
            [
                (Some(first + 1), false, "open"),
                (Some(first + 2), false, "half"),
                (Some(first + 3), false, "shut"),
                (Some(first + 4), false, "open"),
            ]
        );
        assert_eq!(messages[1].qos, QoS::ExactlyOnce);
    }
    Ok(())
}

/// 5.0 §4.4 `[MQTT-4.4.0-1]`: the PUBREL packets, and the PUBLISH packets with
/// DUP 1 and their packet identifiers.
#[test]
fn what_is_under_way_is_sent_again_under_the_same_identifiers() -> TestResult {
    for stopped in STOPPED {
        let mut home = Home::new()?;
        home.connect("lamp", 3600);
        home.broker
            .handle("lamp", subscribe("lamp/#", QoS::ExactlyOnce));
        home.connect("hub", 0);
        for number in 1..=5 {
            let qos = if number == 5 {
                QoS::AtLeastOnce
            } else {
                QoS::ExactlyOnce
            };
            let command = message("lamp/set", &number.to_string());
            home.publish("hub", at(qos, number, command));
        }
        // 3 and then 1 have come, 2 is done with.
        home.broker.handle("lamp", pubrec(3));
        home.broker.handle("lamp", pubrec(1));
        home.broker.handle("lamp", pubrec(2));
        home.broker.handle("lamp", pubcomp(2));

        let mut home = again(home, stopped, &["lamp", "hub"])?;
        let actions = home.connect("lamp", 3600);
        let packets = sent(&actions, "lamp");
        assert_eq!(packets[1..3], [pubrel(3), pubrel(1)]);
        assert_eq!(
            exchanges(&published(&actions, "lamp")),
            [(Some(4), true, "4"), (Some(5), true, "5")]
        );
        // They go on where they were.
        for ack in [pubcomp(3), pubcomp(1), pubrec(4), pubcomp(4), puback(5)] {
            home.broker.handle("lamp", ack);
        }
        let mut home = again(home, stopped, &["lamp"])?;
        let actions = home.connect("lamp", 3600);
        assert_eq!(sent(&actions, "lamp").len(), 1, "{actions:?}");
    }
    Ok(())
}

/// §4.3.3 `[MQTT-4.3.3-10]`: a message at `QoS` 2 whose PUBREC the client has
/// not seen comes to nobody a second time.
#[test]
fn a_message_that_had_come_is_not_taken_for_a_new_one() -> TestResult {
    for stopped in STOPPED {
        let mut home = Home::new()?;
        for client_id in ["button", "lamp"] {
            home.connect(client_id, 3600);
        }
        home.broker
            .handle("lamp", subscribe("button", QoS::ExactlyOnce));
        let press = at(QoS::ExactlyOnce, 7, message("button", "press"));
        home.publish("button", press.clone());
        home.broker.handle("lamp", pubrec(1));
        home.broker.handle("lamp", pubcomp(1));

        let mut home = again(home, stopped, &["button", "lamp"])?;
        home.connect("lamp", 3600);
        home.connect("button", 3600);
        let second = PublishV5 {
            dup: true,
            ..press.clone()
        };
        let actions = home.publish("button", second.clone());
        assert_eq!(published(&actions, "lamp"), []);
        assert_eq!(sent(&actions, "button"), [pubrec(7)]);

        // Without DUP it is a new one ([MQTT-3.3.1-1]): the identifier may be
        // free by now.
        let actions = home.publish("button", press.clone());
        assert_eq!(published(&actions, "lamp").len(), 1);
        // That one is known.
        let actions = home.publish("button", press);
        assert_eq!(published(&actions, "lamp"), []);
        let actions = home.broker.handle("button", pubrel(7));
        let done = PacketV5::PubComp(PubCompV5 {
            packet_id: 7,
            reason_code: cave_home_mqtt::v5::reason::ReasonCode::Success,
            properties: vec![],
        });
        assert_eq!(sent(&actions, "button"), [done]);
        let actions = home.publish("button", second);
        assert_eq!(published(&actions, "lamp").len(), 1);
    }
    Ok(())
}

#[test]
fn subscriptions_are_there_as_they_were_last() -> TestResult {
    for stopped in STOPPED {
        let mut home = Home::new()?;
        home.connect("panel", u32::MAX);
        for (filter, qos) in [
            ("a", QoS::AtLeastOnce),
            ("b/+", QoS::AtLeastOnce),
            ("c/#", QoS::ExactlyOnce),
        ] {
            home.broker.handle("panel", subscribe(filter, qos));
            home.save()?;
        }
        home.broker.handle("panel", unsubscribe("a"));
        home.broker
            .handle("panel", subscribe("b/+", QoS::ExactlyOnce));
        home.save()?;
        let before = home.known();
        let mut home = again(home, stopped, &["panel"])?;
        let after = home.known();
        let session = |kept: &Kept| kept.clients.get("panel").map(|panel| panel.session.clone());
        assert_eq!(session(&after), session(&before));
        assert_eq!(
            session(&after)
                .flatten()
                .map(|session| session.subscriptions.len()),
            Some(2)
        );
    }
    Ok(())
}

/// 5.0 §3.1.2.11.2, 3.1.1 §3.1.2.4.
#[test]
fn a_session_that_ends_with_its_connection_is_not_kept() -> TestResult {
    let mut home = Home::new()?;
    home.connect("app", 0);
    home.broker.handle("app", subscribe("#", QoS::AtLeastOnce));
    home.connect("changes-its-mind", 60);
    home.save()?;
    assert_eq!(home.known().clients.len(), 1);
    // It is back, and wants nothing to be kept.
    home.broker.network_disconnect("changes-its-mind");
    home.connect("changes-its-mind", 0);
    home.save()?;
    assert_eq!(super::kept_on(home.disk.clone())?.clients.len(), 0);
    // Nor are the clients inside the process.
    home.broker.connect_local("hub");
    home.broker
        .handle("$local/hub", subscribe("#", QoS::AtLeastOnce));
    home.save()?;
    let mut home = home.power_cut(SECOND)?;
    assert_eq!(home.known().clients.len(), 0);
    assert_eq!(home.broker.session_count(), 0);
    Ok(())
}

/// Whoever begins a session anew does not find anything of the one before,
/// although both have messages with the same numbers.
#[test]
fn a_session_that_was_begun_anew_has_nothing_of_the_one_before() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    let wait = |home: &mut Home, payloads: &[&str]| {
        home.broker
            .handle("valve", subscribe("valve", QoS::AtLeastOnce));
        home.broker.network_disconnect("valve");
        for payload in payloads {
            home.publish("hub", at(QoS::AtLeastOnce, 1, message("valve", payload)));
        }
    };
    home.connect("valve", 3600);
    wait(&mut home, &["1", "2", "3"]);
    home.save()?;
    let mut anew = hello("valve", 3600);
    anew.clean_start = true;
    home.broker.connect(anew);
    wait(&mut home, &["4"]);
    home.save()?;
    let mut home = home.power_cut(SECOND)?;
    let actions = home.connect("valve", 3600);
    let messages = published(&actions, "valve");
    assert_eq!(exchanges(&messages), [(Some(LATER + 1), false, "4")]);
    Ok(())
}

/// 5.0 §3.1.3.2.2.
#[test]
fn a_will_that_was_held_back_is_published_when_its_time_has_come() -> TestResult {
    for (away, is_out) in [(10, false), (30, true)] {
        let mut home = Home::new()?;
        home.broker
            .connect(with_will(hello("lamp", 3600), "lamp/state", 20));
        home.broker.network_disconnect("lamp");
        let mut home = home.restart(&[], away * SECOND)?;
        assert_eq!(home.retained("#").len(), usize::from(is_out), "{away}");
        home.wait(9 * SECOND);
        assert_eq!(home.retained("#").len(), usize::from(is_out), "{away}");
        home.wait(SECOND);
        assert_eq!(home.retained("#"), [will("lamp/state")]);
        // Once: it is not there any more after the next restart.
        home.connect("hub", 0);
        home.publish("hub", state("lamp/state", ""));
        let mut home = home.restart(&["hub"], 3600 * SECOND)?;
        assert_eq!(home.retained("#"), []);
    }
    // It is not published when the device is back before that.
    let mut home = Home::new()?;
    home.broker
        .connect(with_will(hello("lamp", 3600), "lamp/state", 20));
    home.broker.network_disconnect("lamp");
    let mut home = home.restart(&[], SECOND)?;
    home.connect("lamp", 3600);
    home.broker.handle("lamp", GOODBYE);
    home.wait(60 * SECOND);
    assert_eq!(home.retained("#"), []);
    Ok(())
}

/// The message `with_will` has the broker publish.
fn will(topic: &str) -> PublishV5 {
    state(topic, "gone")
}

/// When the power fails nobody has said goodbye. A device that does not come
/// back is not to be taken for one that is there (5.0 and 3.1.1 §3.1.2.5).
#[test]
fn after_a_power_cut_the_wills_of_those_who_were_there_are_published() -> TestResult {
    let mut home = Home::new()?;
    for (client_id, expiry, delay) in [("a", 0, 0), ("b", 3600, 0), ("c", 3600, 20), ("d", 0, 20)] {
        home.broker
            .connect(with_will(hello(client_id, expiry), client_id, delay));
        home.publish(client_id, state(client_id, "here"));
    }
    home.broker.connect(with_will(hello("e", 0), "e", 0));
    home.broker.handle("e", GOODBYE);
    home.broker.network_disconnect("e");
    home.save()?;
    let mut home = home.power_cut(SECOND)?;
    // "c" has 20 seconds from now to come back; "d" has no session that could
    // last so long.
    let expected = [will("a"), will("b"), state("c", "here"), will("d")];
    assert_eq!(home.retained("#"), expected);
    home.wait(20 * SECOND);
    assert_eq!(home.retained("c"), [will("c")]);
    Ok(())
}

/// The order in which the clients have left decides who goes first when there
/// are too many.
#[test]
fn who_has_been_away_longest_is_known() -> TestResult {
    let mut home = Home::new()?;
    for client_id in ["c", "a", "b"] {
        home.connect(client_id, 3600);
    }
    for client_id in ["b", "c"] {
        home.broker.network_disconnect(client_id);
    }
    home.save()?;
    // "a" was there until the power failed.
    let mut home = home.power_cut(SECOND)?;
    let mut limits = home.broker.session_limits();
    for (max_stored_sessions, left) in [(2, "ac"), (1, "a")] {
        limits.max_stored_sessions = max_stored_sessions;
        home.broker.set_session_limits(limits);
        home.wait(SECOND);
        let clients: String = home.known().clients.into_keys().collect();
        assert_eq!(clients, left);
    }
    // "a" has a place in that order as well, and is the next one to go.
    home.connect("d", 3600);
    home.broker.network_disconnect("d");
    let clients: String = home.known().clients.into_keys().collect();
    assert_eq!(clients, "d");
    Ok(())
}

/// Who may hear what is a matter of the user, and what waits is for the one who
/// had the session last.
#[test]
fn whose_session_it_is_is_known() -> TestResult {
    let mut home = Home::new()?;
    let mut connect = hello("panel", 3600);
    connect.username = Some("anna".to_owned());
    connect.password = Some(bytes::Bytes::from_static(b"pw"));
    home.broker.connect(connect);
    home.save()?;
    let user = |kept: Kept| {
        let panel = kept.clients.get("panel")?;
        panel.session.clone()?.username
    };
    assert_eq!(user(home.known()), Some("anna".to_owned()));
    let mut home = home.restart(&["panel"], SECOND)?;
    assert_eq!(user(home.known()), Some("anna".to_owned()));
    Ok(())
}

/// A message that was sent and has expired is still under way (5.0
/// `[MQTT-4.3.3-7]`), and one that waits is not sent any more.
#[test]
fn time_goes_on_while_the_hub_is_off() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    home.connect("lamp", 3600);
    home.broker.handle("lamp", subscribe("#", QoS::AtLeastOnce));
    let say = |home: &mut Home, seconds, topic: &str| {
        let message = PublishV5 {
            retain: true,
            ..message(topic, topic)
        };
        home.publish(
            "hub",
            for_seconds(seconds, at(QoS::AtLeastOnce, 1, message)),
        )
    };
    let actions = say(&mut home, 30, "sent");
    assert_eq!(published(&actions, "lamp").len(), 1);
    home.broker.network_disconnect("lamp");
    say(&mut home, 30, "short");
    say(&mut home, 100, "long");
    home.wait(10 * SECOND);
    let mut home = home.restart(&["hub"], 50 * SECOND)?;
    let retained = home.retained("#");
    assert_eq!(retained.len(), 1);
    assert_eq!(super::time_left(&retained[0]), Some(40));
    let actions = home.connect("lamp", 3600);
    let messages: Vec<PublishV5> = published(&actions, "lamp");
    assert_eq!(
        exchanges(&messages),
        [(Some(1), true, "sent"), (Some(LATER + 2), false, "long")]
    );
    let left: Vec<_> = messages.iter().map(super::time_left).collect();
    assert_eq!(left, [Some(0), Some(40)]);
    // The session ends as well: an hour after the client has left.
    let lost = home.broker.network_disconnect("lamp");
    assert!(
        !lost
            .iter()
            .any(|action| matches!(action, Action::Drop { .. }))
    );
    let mut home = home.restart(&[], 3599 * SECOND)?;
    assert_eq!(home.broker.session_count(), 1);
    home.wait(SECOND);
    assert_eq!(home.broker.session_count(), 0);
    let home = home.restart(&[], SECOND)?;
    assert_eq!(home.broker.session_count(), 0);
    Ok(())
}

/// The server was stopped, and the next one could not write anything. So the file
/// says that nothing has happened since, and that is not so.
#[test]
fn what_happened_while_the_disk_was_broken_is_not_taken_for_nothing() -> TestResult {
    let mut home = Home::new()?;
    for client_id in ["button", "lamp"] {
        home.connect(client_id, 3600);
    }
    home.broker
        .handle("lamp", subscribe("button", QoS::ExactlyOnce));
    let press = |payload| at(QoS::ExactlyOnce, 7, message("button", payload));
    home.publish("button", press("first"));
    for ack in [pubrec(1), pubcomp(1)] {
        home.broker.handle("lamp", ack);
    }
    let mut home = home.restart(&["button", "lamp"], SECOND)?;
    home.disk.break_down(true);
    assert!(home.save().is_err());
    home.connect("lamp", 3600);
    home.connect("button", 3600);
    home.broker.handle("button", pubrel(7));
    // The lamp has the PUBREC under way for this one when the power fails.
    let actions = home.publish("button", press("second"));
    let known = published(&actions, "lamp");
    assert_eq!(known.len(), 1);

    let mut home = home.power_cut(SECOND)?;
    home.disk.break_down(false);
    home.connect("lamp", 3600);
    home.connect("button", 3600);
    let actions = home.publish("button", press("third"));
    let new = published(&actions, "lamp");
    assert_eq!(new.len(), 1);
    // It is not to be taken for the one the lamp had last.
    assert_ne!(new[0].packet_id, known[0].packet_id);
    Ok(())
}

/// The hub starts again and again. A client that has something from one of the
/// last times is not given its packet identifier for something new.
#[test]
fn packet_identifiers_do_not_come_back_soon() -> TestResult {
    let mut home = Home::new()?;
    home.connect("valve", 3600);
    home.broker
        .handle("valve", subscribe("valve", QoS::AtLeastOnce));
    let mut before: Vec<u16> = Vec::new();
    for number in 0..10_u8 {
        home.connect("hub", 0);
        home.connect("valve", 3600);
        let command = message("valve", "1");
        let actions = home.publish("hub", at(QoS::AtLeastOnce, 1, command));
        let id = published(&actions, "valve")[0].packet_id.ok_or("no id")?;
        for before in &before {
            // On a circle.
            let apart = id.wrapping_sub(*before).min(before.wrapping_sub(id));
            assert!(apart > 2000, "{number}: {id} {before}");
        }
        before.push(id);
        home.broker.handle("valve", puback(id));
        home = again(home, number % 2 == 0, &["hub", "valve"])?;
    }
    Ok(())
}

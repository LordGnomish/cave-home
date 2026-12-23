// SPDX-License-Identifier: Apache-2.0
//! How many messages are under way to a device, and what comes again on its
//! next connection.
//!
//! 5.0 §3.3.4 `[MQTT-3.3.4-9]`, §4.9 (3.1.1 has nothing of the kind; the limit
//! of the broker's own holds for its clients too); §4.4 `[MQTT-4.4.0-1]` in
//! both.

use super::{
    DUP, Device, Home, PUBACK, PUBCOMP, PUBREC, PUBREL, QOS_1, QOS_2, TestResult, VERSIONS,
    Version, ack, connect_v5, open_broker,
};
use cave_home_mqtt::limits::SessionLimits;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_MAX_IN_FLIGHT, Server};
use std::collections::BTreeSet;

/// The limit of the broker's own.
const OWN_LIMIT: u16 = 100;

const MIB: usize = 1024 * 1024;

#[tokio::test]
async fn a_device_that_acknowledges_nothing_is_sent_100_messages() -> TestResult {
    for version in VERSIONS {
        let home = Home::new().await?;
        let mut lamp = home.device(version, "lamp", "cmnd/#", 1).await?;
        let message = |number: u16| {
            let payload = number.to_string();
            version.publish(QOS_1, "cmnd/lamp", Some(number), payload.as_bytes())
        };
        for number in 1..=OWN_LIMIT + 2 {
            home.say("cmnd/lamp", number.to_string(), QoS::AtLeastOnce)
                .await?;
        }
        for number in 1..=OWN_LIMIT {
            lamp.expect(&message(number)).await?;
        }
        lamp.expect_nothing().await?;
        // One acknowledgement, one message.
        lamp.send(&ack(PUBACK, 50)).await?;
        lamp.expect(&message(OWN_LIMIT + 1)).await?;
        lamp.expect_nothing().await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_number_of_messages_under_way_can_be_set() -> TestResult {
    let server = Server::new(open_broker());
    assert_eq!(server.max_in_flight(), OWN_LIMIT);
    assert_eq!(DEFAULT_MAX_IN_FLIGHT, OWN_LIMIT);
    // The broker may have been given a number of its own.
    let mut broker = open_broker();
    broker.set_session_limits(SessionLimits {
        max_in_flight: 7,
        ..SessionLimits::DEFAULT
    });
    assert_eq!(Server::new(broker).max_in_flight(), 7);

    for (set, sent) in [(3, 3), (0, 1)] {
        let server = Server::new(open_broker()).with_max_in_flight(set);
        assert_eq!(server.max_in_flight(), sent);
        let home = Home::of(server).await?;
        for version in VERSIONS {
            let mut lamp = home
                .device(version, &format!("{version:?}"), "t", 1)
                .await?;
            for number in 1..=sent + 1 {
                home.say("t", number.to_string(), QoS::AtLeastOnce).await?;
            }
            for number in 1..=sent {
                let payload = number.to_string();
                lamp.expect(&version.publish(QOS_1, "t", Some(number), payload.as_bytes()))
                    .await?;
            }
            lamp.expect_nothing().await?;
        }
    }
    Ok(())
}

/// The Receive Maximum of 1 (property 0x21) makes one message follow the
/// other (5.0 §4.6, non-normative).
#[tokio::test]
async fn a_v5_device_that_takes_one_message_at_a_time_is_sent_one_at_a_time() -> TestResult {
    const ONE_AT_A_TIME: [u8; 3] = [0x21, 0x00, 0x01];
    let home = Home::new().await?;
    let connect = connect_v5("lamp", 3600, &ONE_AT_A_TIME);
    let (mut lamp, _) = home.accepted(&connect).await?;
    lamp.subscribe(Version::V5, "cmnd/#", 2).await?;
    for (payload, qos) in [
        ("1", QoS::AtLeastOnce),
        ("2", QoS::ExactlyOnce),
        ("3", QoS::AtLeastOnce),
    ] {
        home.say("cmnd/lamp", payload, qos).await?;
    }
    // At QoS 0 nothing is held back.
    home.say("cmnd/lamp", "now", QoS::AtMostOnce).await?;
    let message = |first, packet_id, payload: &[u8]| {
        Version::V5.publish(first, "cmnd/lamp", packet_id, payload)
    };
    lamp.expect(&message(QOS_1, Some(1), b"1")).await?;
    lamp.expect(&message(0x30, None, b"now")).await?;
    lamp.expect_nothing().await?;
    lamp.send(&ack(PUBACK, 1)).await?;
    lamp.expect(&message(QOS_2, Some(2), b"2")).await?;
    lamp.send(&ack(PUBREC, 2)).await?;
    lamp.expect(&ack(PUBREL, 2)).await?;
    lamp.expect_nothing().await?;
    lamp.send(&ack(PUBCOMP, 2)).await?;
    lamp.expect(&message(QOS_1, Some(3), b"3")).await?;
    lamp.expect_nothing().await?;

    // Without an acknowledgement it comes again, and it alone.
    home.say("cmnd/lamp", "4", QoS::AtLeastOnce).await?;
    lamp.lost().await?;
    let (mut lamp, session_present) = home.accepted(&connect).await?;
    assert!(session_present);
    lamp.expect(&message(QOS_1 | DUP, Some(3), b"3")).await?;
    lamp.expect_nothing().await?;
    lamp.send(&ack(PUBACK, 3)).await?;
    lamp.expect(&message(QOS_1, Some(4), b"4")).await
}

#[tokio::test]
async fn a_device_that_comes_back_is_sent_what_it_has_not_acknowledged() -> TestResult {
    for version in VERSIONS {
        let home = Home::new().await?;
        let mut lamp = home.device(version, "lamp", "cmnd/#", 2).await?;
        let message = |first, packet_id, payload: &[u8]| {
            version.publish(first, "cmnd/lamp", Some(packet_id), payload)
        };
        for (number, qos, first) in [
            (1_u16, QoS::ExactlyOnce, QOS_2),
            (2, QoS::AtLeastOnce, QOS_1),
            (3, QoS::ExactlyOnce, QOS_2),
            (4, QoS::AtLeastOnce, QOS_1),
        ] {
            let payload = number.to_string();
            home.say("cmnd/lamp", payload.clone(), qos).await?;
            lamp.expect(&message(first, number, payload.as_bytes()))
                .await?;
        }
        // The first one is received and released, the second one done with.
        lamp.send(&ack(PUBREC, 1)).await?;
        lamp.expect(&ack(PUBREL, 1)).await?;
        lamp.send(&ack(PUBACK, 2)).await?;
        lamp.expect_nothing().await?;
        lamp.lost().await?;
        home.say("cmnd/lamp", "5", QoS::ExactlyOnce).await?;

        let mut lamp = home.returned(version, "lamp").await?;
        lamp.expect(&ack(PUBREL, 1)).await?;
        lamp.expect(&message(QOS_2 | DUP, 3, b"3")).await?;
        lamp.expect(&message(QOS_1 | DUP, 4, b"4")).await?;
        lamp.expect(&message(QOS_2, 5, b"5")).await?;
        lamp.expect_nothing().await?;

        // When everything has been acknowledged, nothing comes again.
        for (step, packet_id) in [(PUBCOMP, 1), (PUBACK, 4)] {
            lamp.send(&ack(step, packet_id)).await?;
        }
        for packet_id in [3, 5] {
            lamp.send(&ack(PUBREC, packet_id)).await?;
            lamp.expect(&ack(PUBREL, packet_id)).await?;
            lamp.send(&ack(PUBCOMP, packet_id)).await?;
        }
        lamp.expect_nothing().await?;
        lamp.lost().await?;
        home.returned(version, "lamp")
            .await?
            .expect_nothing()
            .await?;
    }
    Ok(())
}

/// More than the 65 535 packet identifiers there are.
const MANY: u32 = 70_000;

/// Read the messages of one round and acknowledge each of them. They come in
/// order, under the identifiers in turn.
async fn acknowledge_all(
    version: Version,
    plug: &mut Device,
    numbers: std::ops::Range<u32>,
) -> TestResult {
    for number in numbers {
        let packet_id = u16::try_from(number % 65_535)? + 1;
        let payload = number.to_string();
        plug.expect(&version.publish(QOS_1, "t", Some(packet_id), payload.as_bytes()))
            .await?;
        plug.send(&ack(PUBACK, packet_id)).await?;
    }
    Ok(())
}

#[tokio::test]
async fn more_messages_than_there_are_packet_identifiers_reach_a_device_that_acknowledges_them()
-> TestResult {
    const ROUND: u32 = 1000;
    for version in VERSIONS {
        let home = Home::new().await?;
        // Next to one that does not.
        let mut silent = home.device(version, "silent", "t", 1).await?;
        let mut plug = home.device(version, "plug", "t", 1).await?;
        for begin in (0..MANY).step_by(1000) {
            for number in begin..begin + ROUND {
                home.say("t", number.to_string(), QoS::AtLeastOnce).await?;
            }
            acknowledge_all(version, &mut plug, begin..begin + ROUND).await?;
        }
        plug.expect_nothing().await?;

        // The silent one has been sent as many as may be under way. It is
        // served as before.
        for number in 0..OWN_LIMIT {
            let payload = number.to_string();
            silent
                .expect(&version.publish(QOS_1, "t", Some(number + 1), payload.as_bytes()))
                .await?;
        }
        silent.expect_nothing().await?;
    }
    Ok(())
}

// ---- what is sent at once -----------------------------------------------------------------

/// 5000 retained messages of a kilobyte at `QoS` 1, as in `runtime_backlog.rs`
/// at `QoS` 0. The device gets every one of them.
#[tokio::test]
async fn retained_messages_at_qos_1_are_all_delivered() -> TestResult {
    const RETAINED: usize = 5000;
    let home = Home::new().await?;
    let publisher = home.hub.publisher();
    for number in 0..RETAINED {
        publisher
            .publish_retained(
                &format!("state/{number:04}"),
                vec![0x5a; 1024],
                QoS::AtLeastOnce,
            )
            .await?;
    }
    for version in VERSIONS {
        let (mut panel, _) = home.accepted(&version.connect("panel")).await?;
        let (subscribe, suback) = version.subscribe("state/#", 1);
        panel.send(&subscribe).await?;
        panel.expect(&suback).await?;
        let mut topics = BTreeSet::new();
        for _ in 0..RETAINED {
            let state = panel.next().await?.ok_or("closed instead of a message")?;
            // QoS 1 and RETAIN; the topic name is the first field, the packet
            // identifier follows.
            assert_eq!(state.first(), Some(&(QOS_1 | 0x01)));
            let topic = state.get(5..15).ok_or("no topic name")?;
            let packet_id = state.get(15..17).ok_or("no packet identifier")?;
            topics.insert(topic.to_vec());
            panel.send(&[&[PUBACK, 0x02], packet_id].concat()).await?;
        }
        assert_eq!(topics.len(), RETAINED, "{version:?}");
        panel.expect_nothing().await?;
    }
    Ok(())
}

/// What has waited does not have to fit into the queue of the connection at
/// once: it comes as the device acknowledges it.
#[tokio::test]
async fn more_can_wait_for_a_device_than_the_queue_of_its_connection_holds() -> TestResult {
    const MESSAGES: u16 = 12;
    for version in VERSIONS {
        let server = Server::new(open_broker()).with_max_queued_bytes(3 * MIB);
        let home = Home::of(server).await?;
        let panel = home.device(version, "panel", "camera", 1).await?;
        panel.lost().await?;
        let picture = |number: u16| {
            let mut picture = vec![0x5a; MIB];
            picture[..2].copy_from_slice(&number.to_be_bytes());
            picture
        };
        for number in 1..=MESSAGES {
            home.say("camera", picture(number), QoS::AtLeastOnce)
                .await?;
        }
        let mut panel = home.returned(version, "panel").await?;
        for number in 1..=MESSAGES {
            let expected = version.publish(QOS_1, "camera", Some(number), &picture(number));
            panel.expect(&expected).await?;
            panel.send(&ack(PUBACK, number)).await?;
        }
        panel.expect_nothing().await?;
    }
    Ok(())
}

/// A message alone is delivered whatever the limit on the queue, and it comes
/// again whatever the limit, or the device could never connect again.
#[tokio::test]
async fn a_message_that_is_larger_than_the_queue_comes_again_as_well() -> TestResult {
    for version in VERSIONS {
        let server = Server::new(open_broker()).with_max_queued_bytes(64 * 1024);
        let home = Home::of(server).await?;
        let mut panel = home.device(version, "panel", "camera", 1).await?;
        // The SUBACK has been written when the PINGREQ is answered.
        panel.expect_nothing().await?;
        let picture = vec![0x5a; MIB];
        home.say("camera", picture.clone(), QoS::AtLeastOnce)
            .await?;
        let first = version.publish(QOS_1, "camera", Some(1), &picture);
        panel.expect(&first).await?;
        for _ in 0..3 {
            panel.lost().await?;
            panel = home.returned(version, "panel").await?;
            let again = version.publish(QOS_1 | DUP, "camera", Some(1), &picture);
            panel.expect(&again).await?;
        }
        panel.send(&ack(PUBACK, 1)).await?;
        panel.expect_nothing().await?;
        panel.lost().await?;
        home.returned(version, "panel")
            .await?
            .expect_nothing()
            .await?;
    }
    Ok(())
}

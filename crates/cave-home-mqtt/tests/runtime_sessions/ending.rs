// SPDX-License-Identifier: Apache-2.0
//! When the session of a device ends.
//!
//! 5.0 §3.1.2.11.2 and §3.14.2.2.2: a 5.0 client says how long its session is
//! kept, in the CONNECT and in the DISCONNECT. 3.1.1 §3.1.2.4: a session with
//! Clean Session 0 has no end of its own. Of both, no more than 1000 are stored
//! for devices that are away. When which one ends is a matter of the broker and
//! tested in `sessions`; here is what the devices and the clock have to do with
//! it.

use super::{
    Home, PUBACK, QOS_1, TestResult, VERSIONS, Version, ack, connect_v5, field, open_broker,
    packet, within,
};
use cave_home_mqtt::limits::SessionLimits;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_MAX_STORED_BYTES, DEFAULT_MAX_STORED_SESSIONS, Server};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::time::sleep;

/// DISCONNECT with Reason Code 0x00 and the Session Expiry Interval
/// `interval`, in bytes (5.0 §3.14.2.2.2).
fn disconnect_v5(interval: u32) -> Vec<u8> {
    let interval = interval.to_be_bytes();
    packet(0xe0, &[&[0x00, 0x05, 0x11], &interval[..]].concat())
}

#[tokio::test]
async fn a_session_ends_when_its_interval_has_passed() -> TestResult {
    let home = Home::new().await?;
    let connect = connect_v5("lamp", 1, &[]);
    for _ in 0..2 {
        let (lamp, session_present) = home.accepted(&connect).await?;
        assert!(!session_present);
        lamp.lost().await?;
        // Longer than the interval of one second, however busy the machine is.
        sleep(Duration::from_millis(1100)).await;
    }
    // One whose interval has not passed is there.
    let lamp = home.device(Version::V5, "other lamp", "t", 1).await?;
    lamp.lost().await?;
    home.returned(Version::V5, "other lamp").await?;
    Ok(())
}

#[tokio::test]
async fn a_v5_device_can_end_its_session_with_its_disconnect() -> TestResult {
    let home = Home::new().await?;
    let mut lamp = home.device(Version::V5, "lamp", "t", 1).await?;
    lamp.send(&disconnect_v5(0)).await?;
    // The broker closes the connection then.
    assert_eq!(lamp.next().await?, None);
    let (lamp, session_present) = home.accepted(&Version::V5.connect("lamp")).await?;
    assert!(!session_present);
    lamp.lost().await
}

/// A DISCONNECT that asks for a session to be kept that was to end with the
/// connection is a Protocol Error: the broker answers with DISCONNECT and
/// Reason Code 0x82 (5.0 §3.14.2.2.2, §4.13), and the Will is published.
#[tokio::test]
async fn a_v5_device_cannot_have_a_session_kept_that_it_did_not_ask_for() -> TestResult {
    let home = Home::new().await?;
    let mut panel = home.device(Version::V5, "panel", "status", 1).await?;
    // CONNECT with the Will "gone" on "status" at QoS 1 and no properties: the
    // connect flags 0x04 and 0x08, and after the client identifier the empty
    // Will Properties, the topic and the payload (5.0 §3.1.2, §3.1.3).
    let connect = [
        &field(b"MQTT")[..],
        &[0x05, 0x0c, 0x00, 0x00, 0x00],
        &field(b"lamp"),
        &[0x00],
        &field(b"status"),
        &field(b"gone"),
    ]
    .concat();
    let (mut lamp, _) = home.accepted(&packet(0x10, &connect)).await?;
    lamp.send(&disconnect_v5(3600)).await?;
    lamp.expect(&[0xe0, 0x02, 0x82, 0x00]).await?;
    assert_eq!(lamp.next().await?, None);
    panel
        .expect(&Version::V5.publish(QOS_1, "status", Some(1), b"gone"))
        .await?;
    panel.send(&ack(PUBACK, 1)).await?;
    panel.expect_nothing().await?;
    let (_, session_present) = home.accepted(&Version::V5.connect("lamp")).await?;
    assert!(!session_present);
    Ok(())
}

#[tokio::test]
async fn how_many_sessions_are_stored_can_be_set() -> TestResult {
    let server = Server::new(open_broker());
    assert_eq!(server.max_stored_sessions(), DEFAULT_MAX_STORED_SESSIONS);
    assert_eq!(server.max_stored_sessions(), 1000);
    // The broker may have been given a number of its own.
    let mut broker = open_broker();
    broker.set_session_limits(SessionLimits {
        max_stored_sessions: 7,
        ..SessionLimits::DEFAULT
    });
    assert_eq!(Server::new(broker).max_stored_sessions(), 7);

    for (set, stored) in [(2, 2), (0, 1)] {
        let server = Server::new(open_broker()).with_max_stored_sessions(set);
        assert_eq!(server.max_stored_sessions(), stored);
        let home = Home::of(server).await?;
        for version in VERSIONS {
            for number in 0..4 {
                let device = home
                    .device(version, &format!("{version:?}-{number}"), "t", 1)
                    .await?;
                device.lost().await?;
            }
            // They stay when they are back, and take nobody's place.
            let mut back = Vec::new();
            for number in 0..4 {
                let connect = version.connect(&format!("{version:?}-{number}"));
                let (device, session_present) = home.accepted(&connect).await?;
                assert_eq!(session_present, number >= 4 - stored, "{number}");
                back.push(device);
            }
            for device in &mut back {
                device.expect_nothing().await?;
            }
        }
    }
    Ok(())
}

/// Three devices are away, and there is room for four messages. One message
/// takes 552 bytes, twice 33 for the topic name and 65 for the payload.
#[tokio::test]
async fn how_much_all_sessions_together_store_can_be_set() -> TestResult {
    const ONE: usize = 552 + 2 * 33 + 65;
    let server = Server::new(open_broker());
    assert_eq!(server.max_stored_bytes(), DEFAULT_MAX_STORED_BYTES);
    assert_eq!(server.max_stored_bytes(), 256 * 1024 * 1024);
    let mut broker = open_broker();
    broker.set_session_limits(SessionLimits {
        max_stored_bytes: 70_000,
        ..SessionLimits::DEFAULT
    });
    assert_eq!(Server::new(broker).max_stored_bytes(), 70_000);
    let nothing = Server::new(open_broker()).with_max_stored_bytes(0);
    assert_eq!(nothing.max_stored_bytes(), 1);

    for version in VERSIONS {
        let server = Server::new(open_broker()).with_max_stored_bytes(4 * ONE);
        let home = Home::of(server).await?;
        for topic in ["a", "b", "c"] {
            let device = home.device(version, topic, topic, 1).await?;
            device.lost().await?;
        }
        // The last one is one too many, and "b" takes the most.
        for (topic, payload) in [("a", "1"), ("b", "1"), ("b", "2"), ("a", "2"), ("b", "3")] {
            home.say(topic, payload, QoS::AtLeastOnce).await?;
        }
        home.say("c", "1", QoS::AtLeastOnce).await?;
        for (topic, waiting) in [("a", 2), ("b", 0), ("c", 1)] {
            let (mut device, session_present) = home.accepted(&version.connect(topic)).await?;
            assert_eq!(session_present, waiting > 0, "{version:?}, {topic}");
            for number in 1..=waiting {
                let payload = number.to_string();
                let expected = version.publish(QOS_1, topic, Some(number), payload.as_bytes());
                device.expect(&expected).await?;
            }
            device.expect_nothing().await?;
        }
    }
    Ok(())
}

/// A session that ends in an hour, and one that has no end, do not keep the
/// server: nothing is left of it when the stop is done.
#[tokio::test]
async fn a_server_that_stores_sessions_stops_at_once() -> TestResult {
    let tasks = Handle::current().metrics().num_alive_tasks();
    let server = Arc::new(Server::new(open_broker()));
    let mut listeners = Vec::new();
    let mut address = None;
    // Every listener would keep the timer, and one of them does.
    for _ in 0..3 {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        address = Some(listener.local_addr()?);
        let server = server.clone();
        listeners.push(tokio::spawn(
            async move { server.serve_tcp(listener).await },
        ));
    }
    let home = Home {
        address: address.ok_or("no listener")?,
        hub: server.local_client("hub").await?,
    };
    for version in VERSIONS {
        let device = home
            .device(version, &format!("{version:?}"), "t", 1)
            .await?;
        device.lost().await?;
    }
    within("the stop", server.stop()).await?;
    for listener in listeners {
        within("the end of a listener", listener).await???;
    }
    assert_eq!(Handle::current().metrics().num_alive_tasks(), tasks);
    Ok(())
}

/// Every device of a home has its session, and one that makes up a new client
/// identifier each time does not fill the hub.
#[tokio::test]
async fn a_thousand_sessions_are_stored_and_the_one_away_longest_ends_first() -> TestResult {
    for version in VERSIONS {
        let home = Home::new().await?;
        for number in 0..1002 {
            let connect = version.connect(&format!("device-{number}"));
            let (device, session_present) = home.accepted(&connect).await?;
            assert!(!session_present);
            device.lost().await?;
        }
        let mut back = Vec::new();
        for (number, stored) in [(2, true), (0, false), (1, false), (1001, true)] {
            let connect = version.connect(&format!("device-{number}"));
            let (device, session_present) = home.accepted(&connect).await?;
            assert_eq!(session_present, stored, "{version:?}, {number}");
            back.push(device);
        }
        for device in &mut back {
            device.expect_nothing().await?;
        }
    }
    Ok(())
}

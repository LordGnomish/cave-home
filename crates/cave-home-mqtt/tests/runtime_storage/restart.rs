// SPDX-License-Identifier: Apache-2.0
//! The server is stopped, and another one goes on from there.

use super::device::{
    DUP, PUBACK, PUBCOMP, PUBREC, PUBREL, QOS_1, QOS_2, VERSIONS, Version, ack, connect_v5, field,
};
use super::{Home, QUICK, Scratch, TestResult, open_server, within};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::storage::{Folder, SaveTimes, StorageError};
use std::fs;
use std::time::Duration;

/// The first header byte of a PUBLISH at `QoS` 0 with RETAIN 1 (§3.3.1).
const RETAINED: u8 = 0x31;

/// So much further on the packet identifiers for a client begin after a start.
const LATER: u16 = 40_503;

/// With the usual times nothing would be written in this test but at the stop.
#[tokio::test]
async fn a_restart_costs_the_home_nothing() -> TestResult {
    for version in VERSIONS {
        let scratch = Scratch::new();
        let folder = || Folder::at(&scratch.0);
        let home = Home::on(folder(), SaveTimes::DEFAULT).await?;
        let mut lamp = home.device(version, "lamp", false).await?;
        lamp.subscribe(version, "lamp/set", 2).await?;
        lamp.send(&version.publish(RETAINED, "lamp/name", None, b"Kitchen"))
            .await?;
        lamp.expect_nothing().await?;
        let commands = home.hub.publisher();
        for (payload, qos) in [
            ("one", QoS::ExactlyOnce),
            ("two", QoS::ExactlyOnce),
            ("three", QoS::AtLeastOnce),
        ] {
            commands.publish("lamp/set", payload, qos).await?;
        }
        for (first, id, payload) in [(QOS_2, 1, "one"), (QOS_2, 2, "two"), (QOS_1, 3, "three")] {
            let command = version.publish(first, "lamp/set", Some(id), payload.as_bytes());
            lamp.expect(&command).await?;
        }
        lamp.send(&ack(PUBREC, 1)).await?;
        lamp.expect(&ack(PUBREL, 1)).await?;
        lamp.lost().await?;
        // It sleeps, and is told something.
        commands
            .publish("lamp/set", "four", QoS::AtLeastOnce)
            .await?;
        home.stop().await?;

        let home = Home::on(folder(), SaveTimes::DEFAULT).await?;
        let mut lamp = home.device(version, "lamp", true).await?;
        lamp.expect(&ack(PUBREL, 1)).await?;
        for (first, id, payload) in [
            (QOS_2 | DUP, 2, "two"),
            (QOS_1 | DUP, 3, "three"),
            (QOS_1, LATER + 4, "four"),
        ] {
            let command = version.publish(first, "lamp/set", Some(id), payload.as_bytes());
            lamp.expect(&command).await?;
        }
        for answer in [
            ack(PUBCOMP, 1),
            ack(PUBREC, 2),
            ack(PUBACK, 3),
            ack(PUBACK, LATER + 4),
        ] {
            lamp.send(&answer).await?;
        }
        lamp.expect(&ack(PUBREL, 2)).await?;
        lamp.send(&ack(PUBCOMP, 2)).await?;
        lamp.expect_nothing().await?;
        let mut panel = home.device(version, "panel", false).await?;
        panel.subscribe(version, "lamp/+", 0).await?;
        panel
            .expect(&version.publish(RETAINED, "lamp/name", None, b"Kitchen"))
            .await?;
        home.stop().await?;

        // It has all of it now, and is still subscribed.
        let home = Home::on(folder(), SaveTimes::DEFAULT).await?;
        let mut lamp = home.device(version, "lamp", true).await?;
        lamp.expect_nothing().await?;
        let commands = home.hub.publisher();
        commands
            .publish("lamp/set", "five", QoS::AtMostOnce)
            .await?;
        lamp.expect(&version.publish(0x30, "lamp/set", None, b"five"))
            .await?;
        home.stop().await?;
    }
    Ok(())
}

/// A client can come back to its session with the other version of the protocol,
/// also after a restart.
#[tokio::test]
async fn a_session_belongs_to_the_client_and_not_to_the_version() -> TestResult {
    for (first, then) in [(Version::V311, Version::V5), (Version::V5, Version::V311)] {
        let scratch = Scratch::new();
        let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
        let mut valve = home.device(first, "valve", false).await?;
        valve.subscribe(first, "valve", 1).await?;
        valve.lost().await?;
        let commands = home.hub.publisher();
        commands.publish("valve", "open", QoS::AtLeastOnce).await?;
        home.stop().await?;
        let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
        let mut valve = home.device(then, "valve", true).await?;
        valve
            .expect(&then.publish(QOS_1, "valve", Some(LATER + 1), b"open"))
            .await?;
        home.stop().await?;
    }
    Ok(())
}

/// The Will of a device that was there when the server was stopped is among the
/// retained messages of the next one (5.0 and 3.1.1 §3.1.2.5), and so is one
/// that waited for its Will Delay Interval then.
#[tokio::test]
async fn the_wills_are_there_after_a_stop() -> TestResult {
    let scratch = Scratch::new();
    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    for (client_id, delay) in [("now", 0_u32), ("later", 1)] {
        // Will Flag, Will Retain; the Will Properties with a Will Delay Interval
        // (0x18), the Will Topic and the Will Payload (5.0 §3.1.2.3, §3.1.3).
        let mut connect = connect_v5(client_id, 3600, &[]);
        connect[9] = 0b0010_0100;
        let will = [
            &[5, 0x18][..],
            &delay.to_be_bytes(),
            &field(client_id.as_bytes()),
            &field(b"gone"),
        ]
        .concat();
        connect.extend_from_slice(&will);
        connect[1] += u8::try_from(will.len())?;
        let mut device = super::Device::open(home.address).await?;
        device.send(&connect).await?;
        let connack = device.next().await?.ok_or("closed instead of a CONNACK")?;
        assert_eq!(connack[3], 0, "{connack:02x?}");
        if client_id == "later" {
            device.lost().await?;
        }
    }
    home.stop().await?;
    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    let mut hub = home.server.local_client("other").await?;
    hub.subscribe("#").await?;
    let first = within("the first Will", hub.next()).await?;
    assert_eq!(first.map(|will| will.topic), Some("now".to_owned()));
    let second = within("the second Will", hub.next()).await?;
    assert_eq!(second.map(|will| will.topic), Some("later".to_owned()));
    home.stop().await
}

#[tokio::test]
async fn without_a_place_nothing_is_kept() -> TestResult {
    for version in VERSIONS {
        let home = Home::of(open_server()).await?;
        home.device(version, "lamp", false).await?.lost().await?;
        home.device(version, "lamp", true).await?.lost().await?;
        home.stop().await?;
        let home = Home::of(open_server()).await?;
        home.device(version, "lamp", false).await?;
        home.stop().await?;
    }
    Ok(())
}

/// The file is that of a later version: the first bytes, the version and the
/// checksum of both.
#[tokio::test]
async fn a_file_from_a_newer_version_ends_the_start_with_a_sentence() -> TestResult {
    let scratch = Scratch::new();
    fs::create_dir_all(&scratch.0)?;
    let file = scratch.0.join("messages");
    let head = b"cave-home mqtt\0\n\x00\x02\x47\x05\x80\x11";
    fs::write(&file, head)?;
    let Err(error) = open_server().with_storage(Folder::at(&scratch.0)) else {
        return Err("the server has started".into());
    };
    assert!(matches!(error, StorageError::Newer { version: 2, .. }));
    let text = error.to_string();
    let name = file.display().to_string();
    assert!(text.starts_with(&name), "{text}");
    assert!(text.contains("a newer version of cave-home"), "{text}");
    assert_eq!(fs::read(&file)?, head);
    Ok(())
}

/// Two programs that write into one file would each undo what the other one
/// does.
#[tokio::test]
async fn a_folder_belongs_to_one_server_at_a_time() -> TestResult {
    let scratch = Scratch::new();
    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    let commands = home.hub.publisher();
    commands
        .publish_retained("t", "1", QoS::AtLeastOnce)
        .await?;
    for _ in 0..2 {
        let Err(error) = open_server().with_storage(Folder::at(&scratch.0)) else {
            return Err("a second server has started".into());
        };
        let folder = scratch.0.display().to_string();
        let by = Some(std::process::id());
        assert_eq!(error, StorageError::InUse { folder, by });
        let text = error.to_string();
        let start = format!(
            "{} is in use by another cave-home that is running (process {})",
            scratch.0.display(),
            std::process::id()
        );
        assert!(text.starts_with(&start), "{text}");
    }
    // The first one is not disturbed, and what it knows is there for the next
    // one once it has stopped, also while something of it is still around.
    let server = home.server.clone();
    home.stop().await?;
    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    assert_eq!(home.server.max_connections(), server.max_connections());
    let mut client = home.server.local_client("panel").await?;
    client.subscribe("t").await?;
    let message = within("the retained message", client.next()).await?;
    assert_eq!(message.ok_or("no message")?.payload, "1");
    home.stop().await
}

#[tokio::test]
async fn the_times_can_be_set() -> TestResult {
    let times = open_server().save_times();
    assert_eq!(times, SaveTimes::DEFAULT);
    assert_eq!(times.soon, Duration::from_secs(1));
    assert_eq!(times.apart, Duration::from_secs(60));
    assert_eq!(times.later, Duration::from_secs(300));
    let server: Server = open_server().with_save_times(QUICK);
    assert_eq!(server.save_times(), QUICK);
    Ok(())
}

/// More sessions are kept than by default, and none of them ends because the
/// server has not said so yet.
#[tokio::test]
async fn the_limits_of_the_server_hold_from_the_start() -> TestResult {
    let scratch = Scratch::new();
    let on_disk = |sessions| {
        let server = open_server().with_max_stored_sessions(sessions);
        server.with_storage(Folder::at(&scratch.0))
    };
    let home = Home::of(on_disk(2000)?).await?;
    for number in 0..1010 {
        let client_id = format!("app-{number}");
        home.device(Version::V311, &client_id, false)
            .await?
            .lost()
            .await?;
    }
    home.stop().await?;
    let home = Home::of(on_disk(2000)?).await?;
    home.device(Version::V311, "app-0", true).await?;
    home.stop().await?;
    // "app-0" was the last to leave.
    let home = Home::of(on_disk(1)?).await?;
    let _app = home.device(Version::V311, "app-0", true).await?;
    home.device(Version::V311, "app-1", false).await?;
    home.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! Messages that are worth something for a limited time (Message Expiry
//! Interval, 5.0 §3.3.2.3.3).
//!
//! Only a 5.0 device can publish one, and the hub itself
//! ([`Publisher::expiring_after`](cave_home_mqtt::runtime::Publisher::expiring_after)).
//! Whom it reaches is the same for devices of both versions; a 3.1.1 device is not
//! told the interval.

use super::{Home, QOS_1, TestResult, VERSIONS, Version, field, packet};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, ORDER_LIFETIME};
use std::time::Duration;
use tokio::time::sleep;

/// A PUBLISH of a 5.0 client with the first header byte `first`, and with the
/// Message Expiry Interval `lifetime`: property 0x02, four bytes.
fn publish_for(
    lifetime: u32,
    first: u8,
    topic: &str,
    packet_id: Option<u16>,
    payload: &str,
) -> Vec<u8> {
    let mut body = field(topic.as_bytes());
    body.extend(packet_id.into_iter().flat_map(u16::to_be_bytes));
    body.extend_from_slice(&[0x05, 0x02]);
    body.extend_from_slice(&lifetime.to_be_bytes());
    body.extend_from_slice(payload.as_bytes());
    packet(first, &body)
}

/// `QoS` 1 and RETAIN 1.
const QOS_1_RETAINED: u8 = 0x33;

#[tokio::test]
async fn a_message_reaches_nobody_after_its_time() -> TestResult {
    let home = Home::new().await?;
    let (mut remote, _) = home.accepted(&Version::V5.connect("remote")).await?;
    for version in VERSIONS {
        let lamp = home
            .device(version, &format!("{version:?}"), "cmnd/+", 1)
            .await?;
        lamp.lost().await?;
    }
    // One for a second, one for an hour, and one that is to be stored for a
    // second.
    for (packet_id, lifetime, first, payload) in [
        (1, 1, QOS_1, "blinds open"),
        (2, 3600, QOS_1, "lamp on"),
        (3, 1, QOS_1_RETAINED, "wet paint"),
    ] {
        let message = publish_for(lifetime, first, "cmnd/x", Some(packet_id), payload);
        remote.send(&message).await?;
        // PUBACK with Success.
        remote.expect(&super::ack(super::PUBACK, packet_id)).await?;
    }
    // Longer than the second, however busy the machine is.
    sleep(Duration::from_millis(1100)).await;
    home.say("cmnd/x", "lamp off", QoS::AtLeastOnce).await?;

    for version in VERSIONS {
        let mut lamp = home.returned(version, &format!("{version:?}")).await?;
        let first = lamp.next().await?.ok_or("closed instead of a message")?;
        match version {
            // It has waited for more than a second and not for a minute.
            Version::V5 => {
                let left = (3540..3600)
                    .find(|&left| first == publish_for(left, QOS_1, "cmnd/x", Some(1), "lamp on"));
                assert!(left.is_some(), "{first:02x?}");
            }
            Version::V311 => {
                assert_eq!(first, version.publish(QOS_1, "cmnd/x", Some(1), b"lamp on"));
            }
        }
        lamp.expect(&version.publish(QOS_1, "cmnd/x", Some(2), b"lamp off"))
            .await?;
        lamp.expect_nothing().await?;
        // Nothing is stored for a new subscriber.
        let mut panel = home
            .device(version, &format!("panel-{version:?}"), "cmnd/+", 1)
            .await?;
        panel.expect_nothing().await?;
    }
    Ok(())
}

/// Whoever is there gets the message at once and as it was published.
#[tokio::test]
async fn a_device_is_told_how_long_a_message_is_worth_something() -> TestResult {
    let home = Home::new().await?;
    let (mut remote, _) = home.accepted(&Version::V5.connect("remote")).await?;
    for version in VERSIONS {
        let mut lamp = home
            .device(version, &format!("{version:?}"), "cmnd/+", 0)
            .await?;
        remote
            .send(&publish_for(300, 0x30, "cmnd/x", None, "on"))
            .await?;
        let expected = match version {
            Version::V5 => publish_for(300, 0x30, "cmnd/x", None, "on"),
            Version::V311 => version.publish(0x30, "cmnd/x", None, b"on"),
        };
        lamp.expect(&expected).await?;
    }
    Ok(())
}

/// The hub says it in whole seconds, and a part of one counts as a whole one. The
/// publisher that it had says no more than before.
#[tokio::test]
async fn a_device_is_told_how_long_an_order_of_the_hub_is_worth_something() -> TestResult {
    let home = Home::new().await?;
    let mut lock = home.device(Version::V5, "new", "door", 0).await?;
    let mut old = home.device(Version::V311, "old", "door", 0).await?;
    let publisher = home.hub.publisher();
    for (time, seconds) in [
        (ORDER_LIFETIME, 10),
        (Duration::from_millis(9001), 10),
        (Duration::ZERO, 0),
        (Duration::MAX, u32::MAX),
    ] {
        let order = publisher.expiring_after(time);
        let told = order.publish("door", "unlock", QoS::AtMostOnce).await?;
        assert_eq!(told, Accepted::ForSubscribers);
        lock.expect(&publish_for(seconds, 0x30, "door", None, "unlock"))
            .await?;
        old.expect(&Version::V311.publish(0x30, "door", None, b"unlock"))
            .await?;
    }
    home.say("door", "lock", QoS::AtMostOnce).await?;
    lock.expect(&Version::V5.publish(0x30, "door", None, b"lock"))
        .await
}

/// Neither the session of a device that is away nor the topic keeps it any longer.
#[tokio::test]
async fn an_order_of_the_hub_is_kept_for_nobody_after_its_time() -> TestResult {
    let home = Home::new().await?;
    for version in VERSIONS {
        let name = format!("{version:?}");
        home.device(version, &name, "door", 1).await?.lost().await?;
    }
    let order = home.hub.publisher().expiring_after(Duration::from_secs(1));
    order.publish("door", "unlock", QoS::AtLeastOnce).await?;
    let kept = order.publish_retained("door", "unlatch", QoS::AtLeastOnce);
    kept.await?;
    // Longer than the second, however busy the machine is.
    sleep(Duration::from_millis(1100)).await;
    home.say("door", "lock", QoS::AtLeastOnce).await?;

    for version in VERSIONS {
        let mut lock = home.returned(version, &format!("{version:?}")).await?;
        lock.expect(&version.publish(QOS_1, "door", Some(1), b"lock"))
            .await?;
        lock.expect_nothing().await?;
        let name = format!("panel-{version:?}");
        let mut panel = home.device(version, &name, "door", 1).await?;
        panel.expect_nothing().await?;
    }
    Ok(())
}

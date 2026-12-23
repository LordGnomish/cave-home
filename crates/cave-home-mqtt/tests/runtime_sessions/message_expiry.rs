// SPDX-License-Identifier: Apache-2.0
//! Messages that are worth something for a limited time (Message Expiry
//! Interval, 5.0 §3.3.2.3.3).
//!
//! Only a 5.0 device can publish one. Whom it reaches is the same for devices of
//! both versions; a 3.1.1 device is not told the interval.

use super::{Home, QOS_1, TestResult, VERSIONS, Version, field, packet};
use cave_home_mqtt::packet::QoS;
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

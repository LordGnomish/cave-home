// SPDX-License-Identifier: Apache-2.0
//! How many messages wait for a device that is away or slow.
//!
//! Which messages go first when there are too many is a matter of the broker
//! and tested in `sessions`; what is in the log then is in `log`.

use super::{DUP, Device, Home, PUBACK, QOS_1, TestResult, VERSIONS, Version, ack, open_broker};
use cave_home_mqtt::limits::SessionLimits;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_MAX_WAITING_BYTES, DEFAULT_MAX_WAITING_MESSAGES, Server};
use std::ops::Range;

/// So many messages wait for a device.
pub const LIMIT: u32 = 10_000;

/// So many are under way to it besides, while it is connected.
const UNDER_WAY: u32 = 100;

impl Home {
    /// Publish these numbers, each on a topic of its own under "number".
    pub async fn say_numbers(&self, numbers: Range<u32>) -> TestResult {
        for number in numbers {
            let topic = format!("number/{number}");
            self.say(&topic, number.to_string(), QoS::AtLeastOnce)
                .await?;
        }
        Ok(())
    }
}

impl Device {
    /// These numbers must come next, in order and with the first header byte
    /// `first`. Each is acknowledged.
    pub async fn take_numbers(
        &mut self,
        version: Version,
        first: u8,
        numbers: Range<u32>,
    ) -> TestResult {
        for number in numbers {
            let message = self.next().await?.ok_or("closed instead of a message")?;
            let topic = format!("number/{number}");
            // The packet identifier follows the topic name; the Remaining
            // Length is one byte.
            let at = 4 + topic.len();
            let packet_id = message.get(at..at + 2).ok_or("no packet identifier")?;
            let packet_id = u16::from_be_bytes([packet_id[0], packet_id[1]]);
            let payload = number.to_string();
            let expected = version.publish(first, &topic, Some(packet_id), payload.as_bytes());
            if message != expected {
                return Err(format!("expected {expected:02x?}, got {message:02x?}").into());
            }
            self.send(&ack(PUBACK, packet_id)).await?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn ten_thousand_messages_wait_for_a_device_that_is_away() -> TestResult {
    for version in VERSIONS {
        let home = Home::new().await?;
        let lamp = home.device(version, "lamp", "number/+", 1).await?;
        lamp.lost().await?;
        // Five more than are kept.
        home.say_numbers(0..LIMIT + 5).await?;
        let mut lamp = home.returned(version, "lamp").await?;
        lamp.take_numbers(version, QOS_1, 5..LIMIT + 5).await?;
        lamp.expect_nothing().await?;
        // There is room again.
        home.say_numbers(0..1).await?;
        lamp.take_numbers(version, QOS_1, 0..1).await?;
    }
    Ok(())
}

/// The device reads and does not acknowledge. Another one gets every message
/// meanwhile.
#[tokio::test]
async fn ten_thousand_messages_wait_for_a_device_that_acknowledges_nothing() -> TestResult {
    const MORE: u32 = 5;
    const ALL: u32 = UNDER_WAY + LIMIT + MORE;
    for version in VERSIONS {
        let home = Home::new().await?;
        let mut silent = home.device(version, "silent", "number/+", 1).await?;
        let mut plug = home.device(version, "plug", "number/+", 1).await?;
        for begin in (0..ALL).step_by(1000) {
            let round = begin..ALL.min(begin + 1000);
            home.say_numbers(round.clone()).await?;
            plug.take_numbers(version, QOS_1, round).await?;
        }
        // It is still served.
        for number in 0..UNDER_WAY {
            let topic = format!("number/{number}");
            let packet_id = u16::try_from(number + 1)?;
            let payload = number.to_string();
            let expected = version.publish(QOS_1, &topic, Some(packet_id), payload.as_bytes());
            silent.expect(&expected).await?;
        }
        silent.expect_nothing().await?;

        // When it comes back it acknowledges, and gets the last ones.
        silent.lost().await?;
        let mut silent = home.returned(version, "silent").await?;
        silent
            .take_numbers(version, QOS_1 | DUP, 0..UNDER_WAY)
            .await?;
        silent
            .take_numbers(version, QOS_1, UNDER_WAY + MORE..ALL)
            .await?;
        silent.expect_nothing().await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_number_and_the_memory_can_be_set() -> TestResult {
    let server = Server::new(open_broker());
    assert_eq!(server.max_waiting_messages(), DEFAULT_MAX_WAITING_MESSAGES);
    assert_eq!(server.max_waiting_messages(), 10_000);
    assert_eq!(server.max_waiting_bytes(), DEFAULT_MAX_WAITING_BYTES);
    assert_eq!(server.max_waiting_bytes(), 16 * 1024 * 1024);
    // The broker may have been given limits of its own.
    let mut broker = open_broker();
    broker.set_session_limits(SessionLimits {
        max_waiting_messages: 7,
        max_waiting_bytes: 70_000,
        ..SessionLimits::DEFAULT
    });
    let server = Server::new(broker);
    assert_eq!(server.max_waiting_messages(), 7);
    assert_eq!(server.max_waiting_bytes(), 70_000);

    // What the server is given, and how many of these messages it keeps then:
    // each counts as 552 bytes, twice 40 for the topic name and 65 for the
    // payload.
    let one = 552 + 2 * 40 + 65;
    let default = || Server::new(open_broker());
    for (server, kept) in [
        (default().with_max_waiting_messages(3), 3),
        (default().with_max_waiting_messages(0), 1),
        (default().with_max_waiting_bytes(3 * one), 3),
        (default().with_max_waiting_bytes(3 * one - 1), 2),
        (default().with_max_waiting_bytes(0), 1),
        (
            default()
                .with_max_waiting_messages(4)
                .with_max_waiting_bytes(2 * one),
            2,
        ),
    ] {
        let home = Home::of(server).await?;
        for version in VERSIONS {
            let client_id = format!("{version:?}");
            let lamp = home.device(version, &client_id, "number/+", 1).await?;
            lamp.lost().await?;
            home.say_numbers(0..9).await?;
            let mut lamp = home.returned(version, &client_id).await?;
            lamp.take_numbers(version, QOS_1, 9 - kept..9).await?;
            lamp.expect_nothing().await?;
        }
    }
    Ok(())
}

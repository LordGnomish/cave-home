// SPDX-License-Identifier: Apache-2.0
//! The retained messages of a server that is given more of them than it keeps.
//!
//! Which ones are kept is a matter of the broker and tested in the program
//! `retained`.

use super::{Home, PINGREQ, PINGRESP, TestResult, VERSIONS};
use cave_home_mqtt::packet::QoS;
use std::collections::BTreeSet;

/// So many are kept.
const LIMIT: usize = 10_000;

/// So many are published. Sent at once at `QoS` 0, they would not fit into the
/// queue of a connection, and it would be closed.
const PUBLISHED: usize = 50_000;

/// The first header byte of a PUBLISH at `QoS` 0 with RETAIN 1 (§3.3.1).
const RETAINED: u8 = 0x31;

#[tokio::test]
async fn a_device_that_subscribes_to_everything_is_sent_all_that_is_kept() -> TestResult {
    let home = Home::new().await?;
    let publisher = home.hub.publisher();
    let topic = |number: usize| format!("sensor/{number:05}/temperature");
    for number in 0..PUBLISHED {
        publisher
            .publish_retained(&topic(number), "21.5", QoS::AtLeastOnce)
            .await?;
    }
    for version in VERSIONS {
        let (mut panel, _) = home.accepted(&version.connect("panel")).await?;
        panel.subscribe(version, "#", 0).await?;
        // The answer to this comes behind all of them.
        panel.send(&PINGREQ).await?;
        let mut kept = BTreeSet::new();
        loop {
            let message = panel.next().await?.ok_or("the connection is closed")?;
            if message == PINGRESP {
                break;
            }
            // The number is in the topic name, which begins with the fifth byte.
            let number = message.get(11..16).ok_or("no number")?;
            let number = std::str::from_utf8(number)?.parse()?;
            let expected = version.publish(RETAINED, &topic(number), None, b"21.5");
            assert_eq!(message, expected, "{version:?}");
            assert!(kept.insert(number), "{number} came twice");
        }
        assert_eq!(kept.len(), LIMIT, "{version:?}");
        // The first ones are there, and none of those that came later.
        assert_eq!(kept.last(), Some(&(LIMIT - 1)), "{version:?}");
    }
    Ok(())
}

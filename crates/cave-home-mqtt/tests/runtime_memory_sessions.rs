// SPDX-License-Identifier: Apache-2.0
//! How much memory all sessions together take that are stored for devices that
//! are away: a hundred of them, and 2000 messages for each. Compiled only with
//! `--features runtime`, and on Linux; see `kept/mod.rs` for how the memory is
//! measured and why this test has a binary to itself.
//!
//! By default they take 256 MiB at most. Here it is 32 MiB, which shows the same
//! and is quicker to fill.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod kept;

use cave_home_mqtt::packet::QoS;
use kept::{Home, TestResult, grew_by_at_most, lost, peak_resident_kib, server};

const DEVICES: u16 = 100;

const MESSAGES: u32 = 2000;

const MAX_STORED_BYTES: usize = 32 * 1024 * 1024;

/// By how much the peak resident memory may grow while the messages are
/// published: what is stored at most. All of them together would take more than
/// four times as much.
const ALLOWED_GROWTH_KIB: usize = MAX_STORED_BYTES / 1024;

#[tokio::test]
async fn all_stored_sessions_together_take_no_more_than_they_may() -> TestResult {
    let home = Home::of(server().with_max_stored_bytes(MAX_STORED_BYTES)).await?;
    for number in 0..DEVICES {
        lost(home.device(number).await?).await?;
    }
    let publisher = home.hub.publisher();

    let before = peak_resident_kib()?;
    for number in 0..MESSAGES {
        let topic = format!("sensor/{number:06}");
        publisher
            .publish(&topic, "21.5 °C", QoS::AtLeastOnce)
            .await?;
    }
    grew_by_at_most(
        ALLOWED_GROWTH_KIB,
        before,
        "2000 messages for each of 100 devices",
    )
}

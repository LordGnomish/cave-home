// SPDX-License-Identifier: Apache-2.0
//! How much memory a device can make the server keep that is connected and
//! neither reads nor acknowledges: 64 messages of 1 MiB at `QoS` 1 are published
//! for it. Compiled only with `--features runtime`, and on Linux; see
//! `kept/mod.rs` for how the memory is measured and why this test has a binary
//! to itself.
//!
//! The session keeps 8 MiB of messages that are under way and 16 MiB that wait.
//! What is under way is also in the queue of the connection, where it is the
//! same buffer in memory.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod kept;

use cave_home_mqtt::limits::{DEFAULT_MAX_IN_FLIGHT_BYTES, DEFAULT_MAX_WAITING_BYTES};
use cave_home_mqtt::packet::QoS;
use kept::{Home, TestResult, grew_by_at_most, lost, peak_resident_kib, server};

const MIB: usize = 1024 * 1024;

/// How many messages are published: 64 MiB, and more than twice what may be
/// kept.
const MESSAGES: usize = 64;

/// By how much the peak resident memory may grow meanwhile: what the session
/// keeps at most (24 MiB), and 4 MiB on top. Two messages are on their way at
/// any time, the one that is published and the encoded form of the one that is
/// being written; the rest is room for the allocator.
const ALLOWED_GROWTH_KIB: usize =
    (DEFAULT_MAX_IN_FLIGHT_BYTES + DEFAULT_MAX_WAITING_BYTES + 4 * MIB) / 1024;

/// Publish so many messages of 1 MiB, each with a buffer of its own.
async fn publish(home: &Home, messages: usize) -> TestResult {
    let publisher = home.hub.publisher();
    for number in 0..messages {
        let topic = format!("sensor/{number:06}");
        publisher
            .publish(&topic, vec![0x5a; MIB], QoS::AtLeastOnce)
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_silent_device_makes_the_server_keep_a_limited_amount() -> TestResult {
    let home = Home::of(server()).await?;
    // One round with one message comes first: what is set up once is not what
    // is measured.
    let device = home.device(0).await?;
    publish(&home, 1).await?;
    lost(device).await?;

    let _silent = home.device(1).await?;
    let before = peak_resident_kib()?;
    publish(&home, MESSAGES).await?;
    grew_by_at_most(
        ALLOWED_GROWTH_KIB,
        before,
        "64 messages of 1 MiB for a silent device",
    )
}

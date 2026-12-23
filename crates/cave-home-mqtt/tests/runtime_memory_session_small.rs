// SPDX-License-Identifier: Apache-2.0
//! How much memory the messages take that wait for one device: 200 000 small
//! ones are published while it is away, each on a topic of its own, so that
//! none replaces another. Compiled only with `--features runtime`, and on
//! Linux; see `kept/mod.rs` for how the memory is measured and why this test
//! has a binary to itself.
//!
//! 16 MiB wait at most, counted as the memory they take and not as their
//! length: a message of 23 bytes takes several hundred. This test is about
//! whether that is counted right. The messages are small, so what is measured
//! is nearly all bookkeeping. By default only 10 000 messages wait; here the
//! number is not limited.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod kept;

use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::DEFAULT_MAX_WAITING_BYTES;
use kept::{Home, TestResult, grew_by_at_most, lost, peak_resident_kib, server};
use tokio::io::AsyncReadExt;

const MESSAGES: u32 = 200_000;

/// By how much the peak resident memory may grow while they are published: what
/// waits at most (16 MiB). The count is what the messages take or more, so
/// nothing comes on top. All 200 000 together would take several times as much.
const ALLOWED_GROWTH_KIB: usize = DEFAULT_MAX_WAITING_BYTES / 1024;

#[tokio::test]
async fn what_waits_for_a_device_takes_no_more_than_it_counts_as() -> TestResult {
    let home = Home::of(server().with_max_waiting_messages(usize::MAX)).await?;
    lost(home.device(0).await?).await?;
    let publisher = home.hub.publisher();

    let before = peak_resident_kib()?;
    for number in 0..MESSAGES {
        let topic = format!("sensor/{number:06}");
        publisher
            .publish(&topic, "21.5 °C", QoS::AtLeastOnce)
            .await?;
    }
    grew_by_at_most(ALLOWED_GROWTH_KIB, before, "200 000 messages for a device")?;

    // Tens of thousands are there, the newest. The device comes back and is sent
    // the oldest of them: a fixed header of two bytes, and the topic name with
    // its length.
    let mut device = home.connect(0).await?;
    let mut message = [0_u8; 17];
    device.read_exact(&mut message).await?;
    let first: u32 = std::str::from_utf8(&message[11..])?.parse()?;
    let waiting = MESSAGES - first;
    println!("{waiting} of them wait");
    assert!((10_000..100_000).contains(&waiting), "{waiting}");
    Ok(())
}

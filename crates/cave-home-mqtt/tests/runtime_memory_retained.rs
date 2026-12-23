// SPDX-License-Identifier: Apache-2.0
//! How much memory the retained messages take: 64 pictures of 1 MiB, each on a
//! topic of its own. Compiled only with `--features runtime`, and on Linux; see
//! `kept/mod.rs` for how the memory is measured and why this test has a binary
//! to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod kept;

use cave_home_mqtt::packet::QoS;
use kept::{Home, TestResult, grew_by_at_most, lost, peak_resident_kib, server};

const MIB: usize = 1024 * 1024;

/// How many are published: four times what is kept.
const PICTURES: usize = 64;

/// By how much the peak resident memory may grow meanwhile: what is kept at most
/// (16 MiB), and 4 MiB on top. A picture that is not kept is there while it is
/// published; the rest is room for the allocator.
const ALLOWED_GROWTH_KIB: usize = 20 * MIB / 1024;

#[tokio::test]
async fn retained_messages_take_a_limited_amount() -> TestResult {
    let home = Home::of(server()).await?;
    let publisher = home.hub.publisher();
    // One device and one picture come first: what is set up once is not what is
    // measured.
    lost(home.device(0).await?).await?;
    publisher
        .publish_retained("camera/0", vec![0x5a; MIB], QoS::AtLeastOnce)
        .await?;

    let before = peak_resident_kib()?;
    for number in 1..PICTURES {
        let topic = format!("camera/{number}");
        publisher
            .publish_retained(&topic, vec![0x5a; MIB], QoS::AtLeastOnce)
            .await?;
    }
    grew_by_at_most(ALLOWED_GROWTH_KIB, before, "64 retained pictures of 1 MiB")
}

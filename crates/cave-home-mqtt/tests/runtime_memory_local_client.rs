// SPDX-License-Identifier: Apache-2.0
//! How much memory a client inside the process holds when it takes nothing:
//! 200 000 small messages arrive for it, each on a topic of its own, so that
//! none replaces another. Compiled only with `--features runtime`, and on
//! Linux.
//!
//! 16 MiB of messages wait for it at most, counted as the memory they take
//! and not as their length: a message of 20 bytes takes a few hundred. This
//! test is about whether that is counted right. The messages are small, so
//! what is measured is nearly all bookkeeping.
//!
//! `/proc/self/status` tells the peak of the resident memory ("high water
//! mark", `VmHWM`). It never goes down, so this test is a binary of its own,
//! with nothing else in it.
#![cfg(all(feature = "runtime", target_os = "linux"))]

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_MAX_QUEUED_BYTES, Server};

type TestError = Box<dyn std::error::Error + Send + Sync>;

const MESSAGES: u32 = 200_000;

/// By how much the peak resident memory may grow while they arrive: what
/// waits at most (16 MiB), and a quarter of that on top for the allocator.
/// All 200 000 messages together would take several times as much.
const ALLOWED_GROWTH_KIB: usize = DEFAULT_MAX_QUEUED_BYTES / 1024 * 5 / 4;

/// The peak resident set size of this process in KiB.
fn peak_resident_kib() -> Result<usize, TestError> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .ok_or("/proc/self/status has no VmHWM line")?;
    let kib = line
        .split_whitespace()
        .nth(1)
        .ok_or("VmHWM without a value")?;
    Ok(kib.parse()?)
}

#[tokio::test]
async fn a_client_that_takes_nothing_holds_a_limited_amount() -> Result<(), TestError> {
    let auth = Authenticator::default();
    let server = Server::new(Broker::new(BrokerConfig::default(), auth));
    let mut hub = server.local_client("hub").await?;
    hub.subscribe("#").await?;
    let devices = server.local_client("devices").await?;
    let publisher = devices.publisher();

    let before = peak_resident_kib()?;
    for number in 0..MESSAGES {
        let topic = format!("sensor/{number:06}");
        publisher
            .publish(&topic, "21.5 °C", QoS::AtMostOnce)
            .await?;
    }
    let growth = peak_resident_kib()?.saturating_sub(before);
    println!("{MESSAGES} messages: the peak resident memory grew by {growth} KiB");
    assert!(
        growth <= ALLOWED_GROWTH_KIB,
        "the peak resident memory grew by {growth} KiB, more than {ALLOWED_GROWTH_KIB} KiB"
    );

    // Tens of thousands are there, the newest, and the others are counted.
    let first = hub.next().await.ok_or("the client has ended")?;
    let waiting = u64::from(MESSAGES) - first.missed;
    println!("{waiting} of them wait");
    assert!((10_000..100_000).contains(&waiting), "{waiting}");
    assert_eq!(first.topic, format!("sensor/{:06}", first.missed));
    Ok(())
}

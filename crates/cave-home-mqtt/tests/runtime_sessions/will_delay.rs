// SPDX-License-Identifier: Apache-2.0
//! When the Will of a device that has left arrives.
//!
//! 5.0 §3.1.3.2.2: after its Will Delay Interval, or when its session ends, and
//! not at all if it is back before. Whatever these tests wait for arrives by
//! itself: they do not ask for it.

use super::{Device, Home, QOS_1, TestError, TestResult, Version, connect_v5, field, packet};
use std::time::{Duration, Instant};

const SECOND: Duration = Duration::from_secs(1);

/// CONNECT with Clean Start 0, the Session Expiry Interval `session_expiry`,
/// and the Will "gone" on "status" at `QoS` 1 with the Will Delay Interval
/// `delay`: property 0x18 in the Will Properties (5.0 §3.1.3.2.2).
fn with_will(client_id: &str, session_expiry: u32, delay: u32) -> Vec<u8> {
    let connect = connect_v5(client_id, session_expiry, &[]);
    let mut body = connect[2..].to_vec();
    // The Will Flag and Will QoS 1 in the connect flags, the tenth byte.
    body[7] |= 0x0c;
    body.extend_from_slice(&[0x05, 0x18]);
    body.extend_from_slice(&delay.to_be_bytes());
    body.extend(field(b"status"));
    body.extend(field(b"gone"));
    packet(0x10, &body)
}

/// A home with a panel that shows the status.
async fn home_with_panel() -> Result<(Home, Device), TestError> {
    let home = Home::new().await?;
    let panel = home.device(Version::V5, "panel", "status", 1).await?;
    Ok((home, panel))
}

/// The Will as the panel receives it: without the delay.
fn gone() -> Vec<u8> {
    Version::V5.publish(QOS_1, "status", Some(1), b"gone")
}

#[tokio::test]
async fn a_will_arrives_when_its_delay_has_passed() -> TestResult {
    let (home, mut panel) = home_with_panel().await?;
    let (lamp, _) = home.accepted(&with_will("lamp", 3600, 1)).await?;
    let begin = Instant::now();
    lamp.lost().await?;
    panel.expect(&gone()).await?;
    assert!(begin.elapsed() >= SECOND, "{:?}", begin.elapsed());
    // The session goes on.
    home.returned(Version::V5, "lamp").await?;
    Ok(())
}

/// 5.0 §3.1.2.5, non-normative: "The Client can arrange for the Will Message to
/// notify that Session Expiry has occurred by setting the Will Delay Interval
/// to be longer than the Session Expiry Interval and sending DISCONNECT with
/// Reason Code 0x04 (Disconnect with Will Message)."
#[tokio::test]
async fn a_will_arrives_when_the_session_ends() -> TestResult {
    let (home, mut panel) = home_with_panel().await?;
    let connect = with_will("lamp", 1, 3600);
    let (mut lamp, _) = home.accepted(&connect).await?;
    let begin = Instant::now();
    lamp.send(&[0xe0, 0x01, 0x04]).await?;
    assert_eq!(lamp.next().await?, None);
    panel.expect(&gone()).await?;
    assert!(begin.elapsed() >= SECOND, "{:?}", begin.elapsed());
    let (_, session_present) = home.accepted(&connect).await?;
    assert!(!session_present);
    Ok(())
}

#[tokio::test]
async fn a_device_that_is_back_in_time_was_never_gone() -> TestResult {
    let (home, mut panel) = home_with_panel().await?;
    let connect = with_will("lamp", 3600, 3600);
    for connections in 0..3 {
        let (lamp, session_present) = home.accepted(&connect).await?;
        assert_eq!(session_present, connections > 0);
        lamp.lost().await?;
        panel.expect_nothing().await?;
    }
    // One that begins a new session does not come back: Clean Start 1.
    let mut anew = Version::V5.connect("lamp");
    anew[9] |= 0x02;
    let (_, session_present) = home.accepted(&anew).await?;
    assert!(!session_present);
    panel.expect(&gone()).await
}

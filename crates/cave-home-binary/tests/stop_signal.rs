// SPDX-License-Identifier: Apache-2.0
//! The signal with which the system asks a program to end, while the home is
//! still starting. This process gets it, so the test has a file of its own.

use cave_home_binary::node::LocalNode;
use cave_home_binary::server::{RuntimeConfig, run};
use std::pin::pin;
use std::process::Command;
use std::time::Duration;
use tokio::time::timeout;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn a_signal_during_the_start_stops_the_home_in_order() -> TestResult {
    let mut config = RuntimeConfig::server(LocalNode::new("hub", "127.0.0.1"));
    config.bind_port = 0;
    let mut running = pin!(run(config));
    // The home gets as far as it can without waiting for anything. What it
    // has left to a task has not had its turn yet: there is one thread.
    tokio::select! {
        biased;
        ended = &mut running => return Err(format!("the home has ended: {ended:?}").into()),
        () = std::future::ready(()) => {}
    }
    let sent = Command::new("kill")
        .args(["-s", "TERM", &std::process::id().to_string()])
        .status()?;
    assert!(sent.success());
    timeout(Duration::from_secs(60), running).await??;
    Ok(())
}

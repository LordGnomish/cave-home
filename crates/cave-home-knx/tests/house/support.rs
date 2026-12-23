// SPDX-License-Identifier: Apache-2.0
//! What the tests share.

use cave_home_knx::{GroupAddress, KnxError};
use std::future::Future;
use std::time::Duration;
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(20);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

pub fn group(text: &str) -> Result<GroupAddress, KnxError> {
    Ok(GroupAddress::from_raw(GroupAddress::parse(text)?.raw()))
}

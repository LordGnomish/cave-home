// SPDX-License-Identifier: Apache-2.0
//! For the tests of whoever talks to a console: one that runs on this computer, and
//! the house it knows.

pub mod console;
pub mod house;

use std::future::Future;
use std::time::Duration;
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done in time.
///
/// # Errors
/// It is not.
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

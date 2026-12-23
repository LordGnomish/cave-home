// SPDX-License-Identifier: Apache-2.0
//! Writes down what the helpers are worth, soon after it has changed.

use crate::memory::Memory;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::sleep;

/// How long a change waits for the next one before it is written: a rule often
/// changes several things at once.
const SOON: Duration = Duration::from_secs(1);

/// The longest pause after a save that has failed. The first one is
/// [`SOON`], and each further one twice as long as the one before.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Write what has changed, for as long as this runs. A disk that is full or
/// gone is tried again until it takes it; the log says so once, and once when
/// it is over.
pub async fn keep(memory: Arc<Memory>, changed: Arc<Notify>) {
    loop {
        changed.notified().await;
        let mut pause = SOON;
        let mut has_failed = false;
        loop {
            sleep(pause).await;
            let memory = memory.clone();
            let saved = tokio::task::spawn_blocking(move || memory.save()).await;
            let Err(error) = saved.map_err(io::Error::other).and_then(|saved| saved) else {
                break;
            };
            if !has_failed {
                tracing::error!(
                    target: "cave_home_helpers",
                    "what your switches, numbers and timers are set to is not saved yet: {error}"
                );
                has_failed = true;
            }
            pause = LONGEST_PAUSE.min(pause * 2);
        }
        if has_failed {
            // A warning, so that whoever has read the line above reads this
            // one too.
            tracing::warn!(
                target: "cave_home_helpers",
                "what your switches, numbers and timers are set to is saved now"
            );
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What talks to phones, disks, other servers and the home.

mod actions;
mod board;
mod message;
mod times;

use std::time::{SystemTime, UNIX_EPOCH};

/// The time, in seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

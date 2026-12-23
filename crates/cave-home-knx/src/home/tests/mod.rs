// SPDX-License-Identifier: Apache-2.0
//! What goes by the clock, with a clock that the test turns.

mod asking;
mod climate;
mod cover;
mod light;
mod travel;

use std::time::Duration;

const fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

const fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes * 60)
}

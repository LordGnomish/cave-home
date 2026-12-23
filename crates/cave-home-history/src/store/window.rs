// SPDX-License-Identifier: Apache-2.0
//! Averages, smallest and largest over a stretch of time.

use super::value::{Number, Value};

/// What a number did in a stretch of time that begins at `start`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub start: i64,
    /// For how many milliseconds of it the number was known.
    pub covered: i64,
    /// How often the device said another number.
    pub changes: u32,
    /// The average over the time it was known: a value counts for as long as
    /// it was the value.
    pub mean: Number,
    pub smallest: Number,
    pub largest: Number,
    /// By how much a meter has grown; 0 for anything else.
    pub growth: Number,
}

/// What was the state at the border of a stretch of time.
#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    /// Since when it was.
    pub since: i64,
    pub value: Value,
    /// The last number the device has said up to then, from which a meter
    /// goes on.
    pub number: Option<Number>,
}

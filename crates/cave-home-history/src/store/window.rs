// SPDX-License-Identifier: Apache-2.0
//! Averages, smallest and largest over a stretch of time.

use super::value::{Description, Entry, Number, Value};
use crate::aggregate::bucket_start;
use crate::num::i64_to_f64;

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

/// How the growth of a number is counted, as the statistics of Home Assistant
/// do for the classes of the same names (`sensor/recorder.py`, release
/// 2026.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meter {
    /// It is no meter, but a temperature say.
    None,
    /// It may run backwards: `total`.
    Total,
    /// It only grows, and may begin again at 0: `total_increasing`.
    Increasing,
}

impl Meter {
    pub fn of(description: Option<&Description>) -> Self {
        match description.and_then(|about| about.state_class.as_deref()) {
            Some("total") => Self::Total,
            Some("total_increasing") => Self::Increasing,
            _ => Self::None,
        }
    }

    /// By how much a meter has grown that says `now` after `before`.
    fn growth(self, before: f64, now: f64) -> f64 {
        match self {
            Self::None => 0.0,
            // It has begun again when a tenth is missing. Less than that is a
            // meter that is not exact.
            Self::Increasing if now < before * 0.9 => now,
            Self::Total | Self::Increasing => now - before,
        }
    }
}

/// As many decimals as there are.
const ALL: u8 = u8::MAX;

/// Averages added up to a longer one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sum {
    pub covered: i64,
    pub changes: u32,
    /// The value times the milliseconds for which it was the value.
    area: f64,
    pub smallest: f64,
    pub largest: f64,
    pub growth: f64,
    /// The most decimals a number in it had, [`ALL`] for one that is an `f64`.
    decimals: u8,
}

impl Default for Sum {
    fn default() -> Self {
        Self {
            covered: 0,
            changes: 0,
            area: 0.0,
            smallest: f64::INFINITY,
            largest: f64::NEG_INFINITY,
            growth: 0.0,
            decimals: 0,
        }
    }
}

impl Sum {
    pub fn add(&mut self, window: &Window) {
        self.hold(window.mean.value(), window.covered);
        self.covered += window.covered;
        self.changes = self.changes.saturating_add(window.changes);
        self.smallest = self.smallest.min(window.smallest.value());
        self.largest = self.largest.max(window.largest.value());
        self.growth += window.growth.value();
        for number in [window.smallest, window.largest] {
            self.decimals = self.decimals.max(number.decimals().unwrap_or(ALL));
        }
    }

    fn hold(&mut self, value: f64, time: i64) {
        // A plain product and a sum: the same on every processor.
        let area = value * i64_to_f64(time);
        self.area += area;
    }

    /// The average, `None` if there was no value.
    pub fn mean(&self) -> Option<f64> {
        (self.covered > 0).then(|| self.area / i64_to_f64(self.covered))
    }

    /// It as the window that begins at `start`. The average has two decimals
    /// more than the device says, and the growth as many as the device.
    pub fn window(&self, start: i64) -> Option<Window> {
        let short = |value| Number::rounded(value, self.decimals);
        Some(Window {
            start,
            covered: self.covered,
            changes: self.changes,
            mean: Number::rounded(self.mean()?, self.decimals.saturating_add(2)),
            smallest: short(self.smallest),
            largest: short(self.largest),
            growth: short(self.growth),
        })
    }
}

/// The windows of `width` milliseconds of a number from the time `from` to
/// `to`: `before` was the state until the first of `states`, and each of
/// those is until the next one. There is none for a time without a number.
pub fn windows_of(
    before: Option<&Standing>,
    states: &[Entry],
    (from, to): (i64, i64),
    width: i64,
    meter: Meter,
) -> Vec<Window> {
    let mut windows = Vec::new();
    let mut sum = Sum::default();
    let mut start = bucket_start(from, width);
    let mut last = before.and_then(|before| before.number);
    let mut now = before.and_then(|before| before.value.number());
    let mut at = from;
    let changes = states.iter().filter(|state| (from..to).contains(&state.at));
    let changes = changes.map(|state| (state.at, Some(&state.value)));
    for (until, next) in changes.chain([(to, None)]) {
        // Hold the value up to there, window by window.
        while at < until {
            let end = (start + width).min(until);
            if let Some(number) = now {
                let value = number.value();
                sum.hold(value, end - at);
                sum.covered += end - at;
                sum.smallest = sum.smallest.min(value);
                sum.largest = sum.largest.max(value);
                sum.decimals = sum.decimals.max(number.decimals().unwrap_or(ALL));
                at = end;
            } else {
                at = until;
            }
            if at >= start + width {
                windows.extend(sum.window(start));
                sum = Sum::default();
                start = bucket_start(at, width);
            }
        }
        now = next.and_then(Value::number);
        if let Some(number) = now {
            sum.changes = sum.changes.saturating_add(1);
            if let Some(last) = last {
                sum.growth += meter.growth(last.value(), number.value());
            }
            last = now;
        }
    }
    windows.extend(sum.window(start));
    windows
}

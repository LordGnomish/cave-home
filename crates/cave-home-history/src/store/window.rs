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
    /// By how much a meter has grown; 0 for anything else. Of an angle it is
    /// how far the directions agree: 1 for always the same, 0 for from
    /// everywhere. An angle never has exactly 0: that is a window from before
    /// the number was known to be one, or from version 1.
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

/// How a number is counted, as the statistics of Home Assistant do for the
/// classes of the same names (`sensor/recorder.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meter {
    /// It is no meter, but a temperature say.
    None,
    /// It may run backwards: `total`.
    Total,
    /// It only grows, and may begin again at 0: `total_increasing`. A number
    /// below 0 is a slip, and it goes on from the one before.
    Increasing,
    /// It is a direction in degrees, `measurement_angle`: between 350 and 10
    /// is 0 and not 180.
    Angle,
}

impl Meter {
    pub fn of(description: Option<&Description>) -> Self {
        match description.and_then(|about| about.state_class.as_deref()) {
            Some("total") => Self::Total,
            Some("total_increasing") => Self::Increasing,
            Some("measurement_angle") => Self::Angle,
            _ => Self::None,
        }
    }

    /// Whether it can go on from this number.
    fn goes_on_from(self, number: Number) -> bool {
        self != Self::Increasing || number.value() >= 0.0
    }

    /// By how much a meter has grown that says `now` after `before`.
    fn growth(self, before: f64, now: f64) -> f64 {
        match self {
            Self::None | Self::Angle => 0.0,
            // It has begun again when a tenth is missing. Less than that is a
            // meter that is not exact.
            Self::Increasing if now < before * 0.9 => now,
            Self::Total | Self::Increasing => now - before,
        }
    }
}

/// How the averages of a number are made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub meter: Meter,
    /// When the meter has begun again at 0 and said so (`last_reset`), in
    /// their order. There are some for [`Meter::Total`] only: one that only
    /// grows shows it by its number.
    pub resets: Vec<i64>,
    /// By how much the windows begin later than whole multiples of their
    /// width: where the clock is half an hour off, so are the hours.
    pub later: i64,
}

impl From<Meter> for Rule {
    fn from(meter: Meter) -> Self {
        Self {
            meter,
            resets: Vec::new(),
            later: 0,
        }
    }
}

/// How far the directions of an angle agree at least, 0 being for not known.
const LEAST_SHARE: f64 = 0.000_001;

/// As many decimals as there are.
const ALL: u8 = u8::MAX;

/// Averages added up to a longer one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sum {
    meter: Meter,
    pub covered: i64,
    pub changes: u32,
    /// The value times the milliseconds for which it was the value; of an
    /// angle its way to the east and to the north.
    area: (f64, f64),
    pub smallest: f64,
    pub largest: f64,
    growth: f64,
    /// The most decimals a number in it had, [`ALL`] for one that is an `f64`.
    decimals: u8,
    /// The same for the growth, which comes from the number before as well.
    growth_decimals: u8,
}

impl Sum {
    pub const fn new(meter: Meter) -> Self {
        Self {
            meter,
            covered: 0,
            changes: 0,
            area: (0.0, 0.0),
            smallest: f64::INFINITY,
            largest: f64::NEG_INFINITY,
            growth: 0.0,
            decimals: 0,
            growth_decimals: 0,
        }
    }

    pub fn add(&mut self, window: &Window) {
        let growth = window.growth.value();
        if self.meter != Meter::Angle {
            self.grow(0.0, window.growth);
        }
        let share = match self.meter {
            Meter::Angle if growth > 0.0 => growth,
            Meter::Angle | Meter::None => 1.0,
            Meter::Total | Meter::Increasing => {
                self.growth += growth;
                1.0
            }
        };
        self.hold(window.mean.value(), window.covered, share);
        self.changes = self.changes.saturating_add(window.changes);
        for number in [window.smallest, window.largest] {
            self.meet(number);
        }
    }

    /// The number was this for so many milliseconds, or in so far as `share`
    /// says.
    fn hold(&mut self, value: f64, time: i64, share: f64) {
        // Plain products and sums: the same on every processor.
        let time_held = i64_to_f64(time) * share;
        let (a, b) = if self.meter == Meter::Angle {
            let (sin, cos) = value.to_radians().sin_cos();
            (sin * time_held, cos * time_held)
        } else {
            (value * time_held, 0.0)
        };
        self.area.0 += a;
        self.area.1 += b;
        self.covered += time;
    }

    fn meet(&mut self, number: Number) {
        self.smallest = self.smallest.min(number.value());
        self.largest = self.largest.max(number.value());
        self.decimals = self.decimals.max(number.decimals().unwrap_or(ALL));
    }

    /// A meter has grown by `growth`, which was made from `number`.
    fn grow(&mut self, growth: f64, number: Number) {
        self.growth += growth;
        let decimals = number.decimals().unwrap_or(ALL);
        self.growth_decimals = self.growth_decimals.max(decimals);
    }

    /// The average, `None` if there was no value.
    pub fn mean(&self) -> Option<f64> {
        if self.covered <= 0 {
            None
        } else if self.meter == Meter::Angle {
            let (east, north) = self.area;
            let angle = east.atan2(north).to_degrees().rem_euclid(360.0);
            // A hair less than 0 is rounded to 360.
            Some(if angle < 360.0 { angle } else { 0.0 })
        } else {
            Some(self.area.0 / i64_to_f64(self.covered))
        }
    }

    /// By how much a meter has grown; 0 for what is none.
    pub const fn growth(&self) -> f64 {
        self.growth
    }

    /// It as the window that begins at `start`. The average has two decimals
    /// more than the device says, and the growth as many as the device, also if
    /// the last number has fewer: from 102.5 to 103 it is 0.5.
    pub fn window(&self, start: i64) -> Option<Window> {
        let short = |value| Number::rounded(value, self.decimals);
        let mean = Number::rounded(self.mean()?, self.decimals.saturating_add(2));
        let is_full_circle = self.meter == Meter::Angle && mean.value() >= 360.0;
        Some(Window {
            start,
            covered: self.covered,
            changes: self.changes,
            mean: if is_full_circle { short(0.0) } else { mean },
            smallest: short(self.smallest),
            largest: short(self.largest),
            growth: if self.meter == Meter::Angle {
                let (east, north) = self.area;
                let share = east.hypot(north) / i64_to_f64(self.covered);
                Number::rounded(share.max(LEAST_SHARE), 6)
            } else {
                Number::rounded(self.growth, self.decimals.max(self.growth_decimals))
            },
        })
    }
}

/// The windows of `width` milliseconds of a number from the time `from` to
/// `to`: `before` was the state until the first of `states`, and each of
/// those is until the next one. There is none for a time without a number,
/// and the first one begins at `from`, also where that is within a window.
pub fn windows_of(
    before: Option<&Standing>,
    states: &[Entry],
    (from, to): (i64, i64),
    width: i64,
    rule: &Rule,
) -> Vec<Window> {
    let end_of = |at: i64| bucket_start(at - rule.later, width) + width + rule.later;
    let mut windows = Vec::new();
    let mut sum = Sum::new(rule.meter);
    let (mut start, mut end) = (from, end_of(from));
    // The last number, and a time at which it was that.
    let goes_on = |number: &Number| rule.meter.goes_on_from(*number);
    let mut last = before.and_then(|before| Some((before.since, before.number.filter(goes_on)?)));
    let mut now = before.and_then(|before| before.value.number());
    let mut at = from;
    let changes = states.iter().filter(|state| (from..to).contains(&state.at));
    let changes = changes.map(|state| (state.at, Some(&state.value)));
    for (until, next) in changes.chain([(to, None)]) {
        // Hold the value up to there, window by window.
        while at < until {
            let held = end.min(until);
            if let Some(number) = now {
                sum.hold(number.value(), held - at, 1.0);
                sum.meet(number);
                at = held;
            } else {
                at = until;
            }
            if at >= end {
                windows.extend(sum.window(start));
                sum = Sum::new(rule.meter);
                end = end_of(at);
                start = (end - width).max(from);
            }
        }
        now = next.and_then(Value::number);
        if now.is_some() {
            sum.changes = sum.changes.saturating_add(1);
        }
        if let Some(number) = now.filter(|number| last.is_none() || goes_on(number)) {
            if let Some((since, last)) = last {
                let next = rule.resets.partition_point(|at| *at <= since);
                let next = rule.resets.get(next).filter(|at| **at <= until);
                let has_begun_again = next.is_some();
                let growth = if has_begun_again {
                    number.value()
                } else {
                    rule.meter.growth(last.value(), number.value())
                };
                sum.grow(growth, last);
            }
            last = Some((until, number));
        }
    }
    windows.extend(sum.window(start));
    windows
}

/// When a meter has begun again, by what it said of that (`last_reset`):
/// `before` was that until the first of `states`. Saying it for the first time
/// is none, nor is saying the same again.
pub fn resets(before: Option<&Value>, states: &[Entry]) -> Vec<i64> {
    let mut last = before.filter(|value| **value != Value::Nothing);
    let mut resets = Vec::new();
    for state in states.iter().filter(|state| state.value != Value::Nothing) {
        if last
            .replace(&state.value)
            .is_some_and(|last| *last != state.value)
        {
            resets.push(state.at);
        }
    }
    resets
}

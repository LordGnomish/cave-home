// SPDX-License-Identifier: Apache-2.0
//! What a counter has counted, hour by hour, out of what the history of the home
//! has of it, and whether a counter that says nothing is asleep or gone.

use crate::day::possible;
use std::collections::BTreeMap;

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// What the history has of a counter in an hour, in kWh. An hour in which nothing
/// was known has none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hour {
    /// In milliseconds since 1970.
    pub start: i64,
    /// For how many milliseconds of it the counter was known.
    pub known_for: i64,
    /// What it has counted by the rule for its class.
    pub growth: f64,
    pub smallest: f64,
    pub largest: f64,
}

impl Hour {
    /// Until when the counter was known, if it was so from the beginning.
    fn end(&self) -> i64 {
        self.start + self.known_for.clamp(0, HOUR)
    }
}

/// What the counter has counted in each of `hours`, which are in their order.
///
/// One that says 0 for ten minutes and goes on then has begun again, by the rule
/// that there is for new meters, and counted all of its years at once. So a step
/// that no house can have made since the counter was heard last is what it says
/// more than the hour before, or more than it ever said, and nothing if that cannot
/// be either: the device has another unit now.
///
/// Many are looked at every minute and tell once a day. For all of that day they can
/// have counted, if they say more than ever.
#[must_use]
pub fn steps(hours: &[Hour]) -> BTreeMap<i64, f64> {
    let mut before: Option<&Hour> = None;
    // The most it has said, and when.
    let mut peak: Option<&Hour> = None;
    // The end of the hour in which it said something new last.
    let mut told = i64::MAX;
    let mut steps = BTreeMap::new();
    for hour in hours {
        let is_possible =
            |step: f64, since: i64| step.abs() <= possible((hour.start + HOUR - since) / 1000);
        let step = if is_possible(hour.growth, before.map_or(hour.start, Hour::end)) {
            hour.growth
        } else {
            let more = |known: &Hour, since: i64| {
                let step = hour.largest - known.largest;
                (step >= 0.0 && is_possible(step, since)).then_some(step)
            };
            let more = before
                .and_then(|before| more(before, before.end()))
                .or_else(|| peak.and_then(|peak| more(peak, told.min(peak.end()))));
            more.unwrap_or_default()
        };
        steps.insert(hour.start, step);
        let is_the_same = |known: &Hour| {
            let says = [hour.smallest, hour.largest];
            says.iter().all(|one| one.total_cmp(&known.largest).is_eq())
        };
        if !before.is_some_and(is_the_same) {
            told = hour.end();
        }
        before = Some(hour);
        if peak.is_none_or(|peak| hour.largest >= peak.largest) {
            peak = before;
        }
    }
    steps
}

/// How far a night may begin or end from where the one before did: it gets longer
/// and shorter, there are clouds, and the clock is changed.
const ABOUT: i64 = 2 * HOUR;

/// Whether anything is heard of a counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// It is, or was less than an hour ago.
    Now,
    /// It is not, and was not at this time a day ago either: an inverter that has
    /// no power at night. It counts nothing meanwhile.
    Asleep,
    /// It should be there, and was heard last at this time.
    Last(i64),
    Never,
}

impl Heard {
    /// What `hours` say about it at `now`. To know what it does at night they begin
    /// two days before.
    #[must_use]
    pub fn of(hours: &[Hour], now: i64) -> Self {
        let Some(last) = hours.last().map(Hour::end) else {
            return Self::Never;
        };
        if now - last < HOUR {
            return Self::Now;
        }
        let is_like_today = |two: &[Hour]| {
            let (begin, end) = (two[0].end(), two[1].start + HOUR - two[1].known_for);
            let is_long = end - begin >= ABOUT;
            is_long && (begin + DAY - last).abs() <= ABOUT && now < end + DAY + ABOUT
        };
        if hours.windows(2).any(is_like_today) {
            Self::Asleep
        } else {
            Self::Last(last)
        }
    }
}

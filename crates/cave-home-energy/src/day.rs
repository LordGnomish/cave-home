// SPDX-License-Identifier: Apache-2.0
//! The day of the household, and what its counters have counted since it
//! began.

use cave_home_hub::Clock;
use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use time::{Duration, OffsetDateTime, UtcOffset};

/// How long before midnight a counter may have been read last, so that what it
/// says next belongs to the new day.
const SHORTLY: Duration = Duration::minutes(5);

/// A counter that says less than this part of what it said before has begun
/// again; one that says a little less is wrong for a moment. That is where
/// Home Assistant draws the line (`reset_detected`,
/// `components/sensor/recorder.py`).
const BEGUN_AGAIN: f64 = 0.9;

/// So much a counter of a house can have counted since it was heard last, in
/// kWh: this much at once, and more for each hour. A larger step is no energy.
/// A meter said 0 for a while, or one of several in a sum was not there.
const AT_ONCE: f64 = 20.0;
const EACH_HOUR: f64 = 100.0;

/// The most a counter can have counted in so many `seconds`, in kWh.
pub(crate) fn possible(seconds: i64) -> f64 {
    let time = Duration::seconds(seconds.max(0));
    EACH_HOUR.mul_add(time.as_seconds_f64() / 3600.0, AT_ONCE)
}

/// A day by the clocks of the house. It can have 23 or 25 hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day {
    pub start: OffsetDateTime,
    /// The start of the next one.
    pub end: OffsetDateTime,
}

impl Day {
    /// The hours of the day: when each of them begins.
    pub fn hours(&self) -> impl Iterator<Item = OffsetDateTime> + use<> {
        let Self { start, end } = *self;
        (0..).map_while(move |hour| {
            let hour = start + Duration::hours(hour);
            (hour < end).then_some(hour)
        })
    }
}

/// Knows when the days of the house begin.
#[derive(Debug, Clone)]
pub struct Calendar(TimeZone);

impl Calendar {
    /// That of the time zone of `clock`. For one without a name, the time of
    /// the year at which the clock is now goes for all days.
    #[must_use]
    pub fn of(clock: &Clock) -> Self {
        let named = clock.zone().and_then(|name| TimeZone::get(name).ok());
        let zone = named.unwrap_or_else(|| {
            let seconds = clock.now().offset().whole_seconds();
            TimeZone::fixed(Offset::from_seconds(seconds).unwrap_or(Offset::UTC))
        });
        Self(zone)
    }

    /// `moment` as the clocks of the house show it.
    #[must_use]
    pub fn local(&self, moment: OffsetDateTime) -> OffsetDateTime {
        let offset = Timestamp::from_second(moment.unix_timestamp())
            .ok()
            .map(|moment| self.0.to_offset(moment).seconds())
            .and_then(|seconds| UtcOffset::from_whole_seconds(seconds).ok());
        // Nobody lives where one of these fails: the year 9999.
        offset
            .and_then(|offset| moment.checked_to_offset(offset))
            .unwrap_or(moment)
    }

    /// The day `moment` is in, or the one that many days later. `None` at the
    /// end of the calendar.
    #[must_use]
    pub fn day(&self, moment: OffsetDateTime, later: i32) -> Option<Day> {
        let at = Timestamp::from_second(moment.unix_timestamp()).ok()?;
        let date = at.to_zoned_datetime(self.0.clone()).date();
        let start_of = |later: i32| {
            let date = date
                .checked_add(jiff::Span::new().try_days(later).ok()?)
                .ok()?;
            let start = date
                .to_zoned_datetime(self.0.clone())
                .ok()?
                .start_of_day()
                .ok()?;
            let offset = UtcOffset::from_whole_seconds(start.offset().seconds()).ok()?;
            let start = OffsetDateTime::from_unix_timestamp(start.timestamp().as_second()).ok()?;
            Some(start.to_offset(offset))
        };
        Some(Day {
            start: start_of(later)?,
            end: start_of(later.checked_add(1)?)?,
        })
    }
}

/// One counter of energy, in kWh.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Counter {
    /// What it said when counting began, or 0 if it has begun again since. It
    /// moves along with steps that are no energy.
    base: f64,
    last: f64,
    /// What it had counted before it began again.
    before: f64,
    /// When it was heard last, in seconds after 1970.
    #[serde(default)]
    heard: i64,
    /// When it said something new last: many are looked at every few seconds,
    /// and tell once an hour or once a day.
    #[serde(default)]
    changed: i64,
    /// What it said before it fell, until it goes up again, or else 0.
    #[serde(default)]
    peak: f64,
}

impl Counter {
    /// One that says `value` when counting begins, which is `now`.
    #[must_use]
    pub const fn from(value: f64, now: OffsetDateTime) -> Self {
        Self {
            base: value,
            last: value,
            before: 0.0,
            heard: now.unix_timestamp(),
            changed: now.unix_timestamp(),
            peak: 0.0,
        }
    }

    /// The counter says `value` `now`.
    pub fn hear(&mut self, value: f64, now: OffsetDateTime) {
        if value < 0.0 {
            return;
        }
        let now = now.unix_timestamp();
        if self.changed == 0 {
            // It comes from a file that does not say it yet.
            self.changed = self.heard;
        }
        let possible = |since: i64| possible(now.saturating_sub(since));
        if value < BEGUN_AGAIN * self.last {
            self.before += self.last - self.base;
            self.base = if value > possible(self.heard) {
                value
            } else {
                0.0
            };
            self.peak = self.peak.max(self.last);
            self.last = value;
            self.changed = now;
        } else if value > self.last {
            let step = value - self.last;
            // It was not there for a while, and goes on where it was.
            let is_back = self.peak > 0.0 && value >= BEGUN_AGAIN * self.peak;
            if step > possible(self.changed) || (is_back && step > AT_ONCE) {
                self.base += step;
            }
            // One that goes up from below has begun a new count.
            self.peak = 0.0;
            self.last = value;
            self.changed = now;
        }
        self.heard = now;
    }

    /// Another day begins, and the counter `says` this if it is known. If that
    /// is a little less than before, it is right from now on.
    fn begin(&mut self, says: Option<f64>) {
        let less = says.filter(|says| (BEGUN_AGAIN * self.last..self.last).contains(says));
        let value = less.unwrap_or(self.last);
        (self.base, self.last, self.before) = (value, value, 0.0);
    }

    /// What it has counted since the start.
    #[must_use]
    pub fn sum(&self) -> f64 {
        self.before + self.last - self.base
    }
}

/// Several counters, all from the same moment on: midnight, or the moment on
/// this day from which all of them were known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DaySums(Option<Since>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Since {
    #[serde(with = "time::serde::timestamp")]
    began: OffsetDateTime,
    #[serde(with = "time::serde::timestamp")]
    heard: OffsetDateTime,
    counters: BTreeMap<String, Counter>,
}

impl DaySums {
    /// The counters say `values` now, on the day `day`. `None` is one that
    /// says nothing at the moment.
    ///
    /// Counting begins when all of them are known. A counter that is away for
    /// a while makes up for it when it is back on the same day. One that was
    /// away at midnight has counted nobody knows what for which day, so that
    /// day begins for all of them when it is back.
    pub fn hear(&mut self, now: OffsetDateTime, day: &Day, values: &BTreeMap<String, Option<f64>>) {
        let known: BTreeMap<&String, f64> = values
            .iter()
            .filter_map(|(name, value)| Some((name, (*value)?)))
            .collect();
        let all_known = known.len() == values.len() && !values.is_empty();
        let since = self
            .0
            .as_mut()
            .filter(|since| since.counters.keys().eq(values.keys()) && since.began < day.end);
        match since {
            Some(since) if since.began >= day.start => {
                since.hear(&known, now);
                if all_known {
                    since.heard = now;
                }
            }
            Some(since) if all_known && since.heard >= day.start - SHORTLY => {
                for (name, counter) in &mut since.counters {
                    counter.begin(known.get(name).copied());
                }
                since.hear(&known, now);
                since.began = day.start;
                since.heard = now;
            }
            _ if all_known => {
                let counters = known
                    .into_iter()
                    .map(|(name, value)| (name.clone(), Counter::from(value.max(0.0), now)))
                    .collect();
                self.0 = Some(Since {
                    began: now,
                    heard: now,
                    counters,
                });
            }
            _ => {}
        }
    }

    /// Since when they count on `day`, if they have begun.
    #[must_use]
    pub fn began(&self, day: &Day) -> Option<OffsetDateTime> {
        let since = self.0.as_ref()?;
        (day.start..day.end)
            .contains(&since.began)
            .then_some(since.began)
    }

    /// What the counter `name` has counted since then.
    #[must_use]
    pub fn sum(&self, name: &str) -> Option<f64> {
        Some(self.0.as_ref()?.counters.get(name)?.sum())
    }
}

impl Since {
    fn hear(&mut self, known: &BTreeMap<&String, f64>, now: OffsetDateTime) {
        for (name, value) in known {
            if let Some(counter) = self.counters.get_mut(*name) {
                counter.hear(*value, now);
            }
        }
    }
}

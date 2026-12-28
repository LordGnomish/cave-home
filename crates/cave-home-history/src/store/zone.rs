// SPDX-License-Identifier: Apache-2.0
//! Days, weeks and months as the people in the home count them.

use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// How long a time an average is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Period {
    Hour,
    /// From midnight to midnight, which is 23 or 25 hours on the days on
    /// which the clock changes.
    Day,
    /// From Monday to Sunday.
    Week,
    Month,
}

/// The time zone of a home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone(TimeZone);

impl Zone {
    /// The zone with this name in the time zone database, `Europe/Istanbul`
    /// say, `None` if there is none.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        TimeZone::get(name).ok().map(Self)
    }

    #[must_use]
    pub const fn utc() -> Self {
        Self(TimeZone::UTC)
    }

    /// The beginning and the end of the hour, day, week or month in which the
    /// time `at` is.
    #[must_use]
    pub fn around(&self, at: i64, period: Period) -> (i64, i64) {
        self.dates(at, period).unwrap_or_else(|| {
            // An hour, or a time no calendar has.
            let hour = super::segment::HOUR;
            // Where the clock is half an hour off, the hour is as well.
            let off = self.offset(at).rem_euclid(hour);
            let start = (at + off).div_euclid(hour) * hour - off;
            (start, start + hour)
        })
    }

    /// How many milliseconds after the hour in UTC an hour begins here.
    pub(super) fn later(&self, at: i64) -> i64 {
        (-self.offset(at)).rem_euclid(super::segment::HOUR)
    }

    fn offset(&self, at: i64) -> i64 {
        Timestamp::from_millisecond(at)
            .map_or(0, |at| i64::from(self.0.to_offset(at).seconds()) * 1_000)
    }

    fn dates(&self, at: i64, period: Period) -> Option<(i64, i64)> {
        let at = Timestamp::from_millisecond(at).ok()?;
        let day = self.0.to_datetime(at).date();
        let (first, next) = match period {
            Period::Hour => return None,
            Period::Day => (day, day.tomorrow().ok()?),
            Period::Week => {
                let since = day.weekday().since(Weekday::Monday);
                let monday = day.checked_sub(i64::from(since).days()).ok()?;
                (monday, monday.checked_add(7.days()).ok()?)
            }
            Period::Month => {
                let first = day.first_of_month();
                (first, first.checked_add(1.month()).ok()?)
            }
        };
        Some((self.midnight(first)?, self.midnight(next)?))
    }

    /// When `day` begins: a little later than midnight where the clock is
    /// put forward at midnight.
    fn midnight(&self, day: Date) -> Option<i64> {
        let start = day
            .to_zoned_datetime(self.0.clone())
            .ok()?
            .start_of_day()
            .ok()?;
        Some(start.timestamp().as_millisecond())
    }
}

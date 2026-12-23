// SPDX-License-Identifier: Apache-2.0
//! Which copies are kept.

use jiff::civil::{Date, ISOWeekDate};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// How long every copy is kept: somebody who makes one, breaks something and
/// makes another one has both.
const ALL_OF_THEM: SignedDuration = SignedDuration::from_hours(48);

/// How many copies are kept: the last one of each of the last days, weeks and
/// months of which there is one. The newest is always kept, and so are those of
/// the last two days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keep {
    pub daily: u16,
    pub weekly: u16,
    pub monthly: u16,
}

impl Default for Keep {
    /// A week of days, a month of weeks and a year of months.
    fn default() -> Self {
        Self {
            daily: 7,
            weekly: 4,
            monthly: 12,
        }
    }
}

impl Keep {
    /// Which of the copies made at `times` may go after a good one was made at
    /// `now`. Days are those of `zone`.
    ///
    /// A clock may have been wrong: a copy from the future is no reason for
    /// another one to go, nor is it one to keep this one for ever.
    #[must_use]
    pub fn too_many(
        &self,
        times: &BTreeSet<Timestamp>,
        now: Timestamp,
        zone: &TimeZone,
    ) -> Vec<Timestamp> {
        let mut days = Periods::new(self.daily, |date: Date| date);
        let mut weeks = Periods::new(self.weekly, |date: Date| {
            let week: ISOWeekDate = date.iso_week_date();
            (week.year(), week.week())
        });
        let mut months = Periods::new(self.monthly, |date: Date| (date.year(), date.month()));
        let mut go = Vec::new();
        for time in times.iter().rev().filter(|time| **time <= now) {
            let date = zone.to_datetime(*time).date();
            // Each of them has to hear of it.
            let is_kept = [days.keeps(date), weeks.keeps(date), months.keeps(date)];
            let is_young = now.duration_since(*time) < ALL_OF_THEM;
            if !is_young && !is_kept.contains(&true) {
                go.push(*time);
            }
        }
        go
    }
}

/// The last days, weeks or months.
struct Periods<P, F> {
    left: u16,
    last: Option<P>,
    of: F,
}

impl<P: PartialEq, F: Fn(Date) -> P> Periods<P, F> {
    const fn new(left: u16, of: F) -> Self {
        Self {
            left,
            last: None,
            of,
        }
    }

    /// Whether a copy of `date` is the last one of a period that is kept. They
    /// come from the newest to the oldest.
    fn keeps(&mut self, date: Date) -> bool {
        let period = Some((self.of)(date));
        if self.left == 0 || self.last == period {
            return false;
        }
        self.last = period;
        self.left -= 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Keep;
    use jiff::tz::TimeZone;
    use jiff::{SignedDuration, Timestamp};
    use std::collections::BTreeSet;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn days(days: i64) -> SignedDuration {
        SignedDuration::from_hours(24 * days)
    }

    /// Two years, with a copy every night.
    #[test]
    fn a_week_of_days_a_month_of_weeks_and_a_year_of_months() -> TestResult {
        let zone = TimeZone::get("Europe/Istanbul")?;
        let begin: Timestamp = "2027-01-01T00:30:00Z".parse()?;
        let mut there = BTreeSet::new();
        for day in 0..731 {
            let now = begin + days(day);
            there.insert(now);
            for gone in Keep::default().too_many(&there, now, &zone) {
                there.remove(&gone);
            }
            assert!(there.contains(&now));
            assert!(there.len() <= 23, "{}", there.len());
        }
        let left: Vec<String> = there
            .iter()
            .map(|time| time.strftime("%F").to_string())
            .collect();
        // 2028-12-31 is a Sunday: the last day of a week, a month and a year.
        let expected = [
            "2028-01-31",
            "2028-02-29",
            "2028-03-31",
            "2028-04-30",
            "2028-05-31",
            "2028-06-30",
            "2028-07-31",
            "2028-08-31",
            "2028-09-30",
            "2028-10-31",
            "2028-11-30",
            "2028-12-10",
            "2028-12-17",
            "2028-12-24",
            "2028-12-25",
            "2028-12-26",
            "2028-12-27",
            "2028-12-28",
            "2028-12-29",
            "2028-12-30",
            "2028-12-31",
        ];
        assert_eq!(left, expected);
        Ok(())
    }

    /// The hub was off for years. What there is stays, the newest anyway.
    #[test]
    fn old_copies_are_kept_when_there_are_no_others() -> TestResult {
        let old: Timestamp = "2020-05-05T02:00:00Z".parse()?;
        let now: Timestamp = "2027-05-05T02:00:00Z".parse()?;
        let there = BTreeSet::from([old, now]);
        assert!(
            Keep::default()
                .too_many(&there, now, &TimeZone::UTC)
                .is_empty()
        );
        let nothing = Keep {
            daily: 0,
            weekly: 0,
            monthly: 0,
        };
        assert_eq!(nothing.too_many(&there, now, &TimeZone::UTC), [old]);
        Ok(())
    }

    /// Whoever makes one, breaks something and makes another one needs the
    /// first.
    #[test]
    fn all_copies_of_two_days_are_kept() -> TestResult {
        let now: Timestamp = "2027-05-05T20:00:00Z".parse()?;
        let hours = |hours| now - SignedDuration::from_hours(hours);
        let there = BTreeSet::from([hours(50), hours(47), hours(46), hours(1), now]);
        let nothing = Keep {
            daily: 0,
            weekly: 0,
            monthly: 0,
        };
        assert_eq!(nothing.too_many(&there, now, &TimeZone::UTC), [hours(50)]);
        Ok(())
    }

    /// The clock was wrong once: the copies from then do not push out others.
    #[test]
    fn a_copy_from_the_future_does_not_count() -> TestResult {
        let now: Timestamp = "2027-05-05T02:00:00Z".parse()?;
        let future = (1..=30).map(|day| now + days(day));
        let past = (0..7).map(|day| now - days(day));
        let there: BTreeSet<Timestamp> = future.chain(past).collect();
        assert!(
            Keep::default()
                .too_many(&there, now, &TimeZone::UTC)
                .is_empty()
        );
        Ok(())
    }
}

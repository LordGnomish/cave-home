// SPDX-License-Identifier: Apache-2.0
//! When a home makes its copies: at a quiet minute of the night.

use jiff::Timestamp;
use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, ToSpan};

/// The earliest minute, and how many there are to choose from. Between ten past
/// three and ten to five nearly everybody sleeps, and in most places of the
/// world no clock is turned then. A copy that somebody else makes from the first
/// one on, a line for cron for example, is that of this night.
pub const FIRST: Time = Time::constant(3, 10, 0, 0);
const MINUTES: u32 = 100;

/// When all of them are over.
pub const END: Time = Time::constant(4, 50, 0, 0);

/// The minute of the home with this number. The homes of a street do not all
/// write to the same drive in the same minute.
pub fn quiet_minute(home: &str) -> Time {
    let number = home.bytes().fold(0_u32, |number, byte| {
        number.wrapping_mul(31).wrapping_add(byte.into())
    });
    FIRST.wrapping_add(i64::from(number % MINUTES).minutes())
}

/// The last time up to `now` that it was `minute` on the clocks of `zone`.
pub fn last(now: Timestamp, zone: &TimeZone, minute: Time) -> Option<Timestamp> {
    around(now, zone, minute).filter(|time| *time <= now).max()
}

/// The first time after `now` that it will be `minute` on the clocks of `zone`.
pub fn next(now: Timestamp, zone: &TimeZone, minute: Time) -> Option<Timestamp> {
    around(now, zone, minute).filter(|time| *time > now).min()
}

/// That minute of the days around `now`. On a day on which the clocks skip it,
/// it is that much later.
fn around(now: Timestamp, zone: &TimeZone, minute: Time) -> impl Iterator<Item = Timestamp> {
    let today = zone.to_datetime(now).date();
    (-1..=1).filter_map(move |days: i64| {
        let day = today.checked_add(days.days()).ok()?;
        zone.to_timestamp(day.to_datetime(minute)).ok()
    })
}

/// What is known when the home asks itself whether to make a copy.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    pub now: Timestamp,
    /// When it was the [`FIRST`] minute of the night whose quiet one was last.
    pub since: Timestamp,
    /// When the last good copy was made.
    pub last_good: Option<Timestamp>,
    /// When the last attempt was made, if it has failed.
    pub failed: Option<Timestamp>,
    pub again_after: SignedDuration,
}

impl Moment {
    /// Whether it is time for a copy. Times from the future are those of a clock
    /// that was wrong, and count for nothing.
    pub fn is_due(&self) -> bool {
        let has_one = |good| (self.since..=self.now).contains(&good);
        let was_just_tried =
            |tried| tried <= self.now && self.now.duration_since(tried) < self.again_after;
        !self.last_good.is_some_and(has_one) && !self.failed.is_some_and(was_just_tried)
    }
}

#[cfg(test)]
mod tests {
    use super::{END, FIRST, MINUTES, Moment, last, next, quiet_minute};
    use jiff::civil::{Time, time};
    use jiff::tz::TimeZone;
    use jiff::{SignedDuration, Timestamp, ToSpan};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_quiet_minute_is_always_the_same_and_at_night() {
        let mut minutes = std::collections::BTreeSet::new();
        for number in 0..1_000_u32 {
            let home = format!("{number:016x}");
            let minute = quiet_minute(&home);
            assert_eq!(minute, quiet_minute(&home));
            assert!(minute >= time(3, 10, 0, 0) && minute < time(4, 50, 0, 0));
            minutes.insert(minute);
        }
        assert!(minutes.len() > 50, "{}", minutes.len());
        assert_eq!(FIRST.wrapping_add(i64::from(MINUTES).minutes()), END);
    }

    /// Berlin has a day without 2:30 and one with two of them, Tehran is half
    /// an hour off, and Apia had no 30 December in 2011.
    #[test]
    fn every_night_has_one_quiet_minute() -> TestResult {
        let half_past: Time = time(2, 30, 0, 0);
        for (zone, begin, nights) in [
            ("Europe/Berlin", "2027-01-01T12:00:00Z", 365),
            ("Asia/Tehran", "2027-01-01T12:00:00Z", 365),
            ("Pacific/Apia", "2011-12-01T12:00:00Z", 59),
        ] {
            let zone = TimeZone::get(zone)?;
            let mut now: Timestamp = begin.parse()?;
            let hours = if nights == 365 { 365 * 24 } else { 59 * 24 };
            let end = now + SignedDuration::from_hours(hours);
            let mut found = 0;
            while let Some(night) = next(now, &zone, half_past).filter(|night| *night < end) {
                assert_eq!(last(night, &zone, half_past), Some(night));
                let past = night.duration_since(now);
                assert!(past > SignedDuration::ZERO && past < SignedDuration::from_hours(26));
                assert!((2..=3).contains(&zone.to_datetime(night).hour()));
                now = night;
                found += 1;
            }
            assert_eq!(found, nights, "{zone:?}");
        }
        Ok(())
    }

    #[test]
    fn a_copy_is_due_once_a_night_and_an_hour_after_a_failure() -> TestResult {
        let at = |time: &str| -> Result<Timestamp, jiff::Error> {
            format!("2027-06-0{time}:00Z").parse()
        };
        let since = at("2T03:10")?;
        for (now, last_good, failed, due) in [
            ("2T03:20", None, None, true),
            ("2T03:20", Some("1T03:20"), None, true),
            ("2T09:00", Some("1T23:59"), None, true),
            ("2T03:20", Some("2T03:09"), None, true),
            // Somebody has made one this night.
            ("2T03:20", Some("2T03:17"), None, false),
            ("2T09:00", Some("2T03:21"), None, false),
            ("2T03:50", Some("1T03:20"), Some("2T03:20"), false),
            ("2T04:20", Some("1T03:20"), Some("2T03:20"), true),
            // The clock was wrong.
            ("2T09:00", Some("9T03:20"), Some("9T03:20"), true),
        ] {
            let moment = Moment {
                now: at(now)?,
                since,
                last_good: last_good.map(at).transpose()?,
                failed: failed.map(at).transpose()?,
                again_after: SignedDuration::from_hours(1),
            };
            assert_eq!(moment.is_due(), due, "{moment:?}");
        }
        Ok(())
    }
}

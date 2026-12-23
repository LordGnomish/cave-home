// SPDX-License-Identifier: Apache-2.0
//! Times of day and days of the week, as a rule names them, and when a clock
//! shows them next.

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, Time};

use super::zone::Zone;

/// A day of the week, `mon` to `sun` (`WEEKDAYS` in `const.py`, release
/// 2026.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub(crate) const ALL: [Self; 7] = [
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];
}

impl From<time::Weekday> for Weekday {
    fn from(day: time::Weekday) -> Self {
        match day {
            time::Weekday::Monday => Self::Mon,
            time::Weekday::Tuesday => Self::Tue,
            time::Weekday::Wednesday => Self::Wed,
            time::Weekday::Thursday => Self::Thu,
            time::Weekday::Friday => Self::Fri,
            time::Weekday::Saturday => Self::Sat,
            time::Weekday::Sunday => Self::Sun,
        }
    }
}

/// `7:05`, `07:05` or `07:05:30` as a time of day.
#[must_use]
pub fn time_of_day(text: &str) -> Option<Time> {
    let number = |digits: &str| -> Option<u8> {
        let is_number =
            (1..=2).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse().ok().filter(|_| is_number)
    };
    let mut parts = text.trim().split(':');
    let (hour, minute) = (number(parts.next()?)?, number(parts.next()?)?);
    let second = parts.next().map_or(Some(0), number)?;
    match parts.next() {
        None => Time::from_hms(hour, minute, second).ok(),
        Some(_) => None,
    }
}

/// The last number the hand for the hours can point to.
pub const LAST_HOUR: u8 = 23;
/// The same for those of the minutes and the seconds.
pub const LAST_MINUTE: u8 = 59;

/// The numbers that count of those a hand can point to, a bit for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numbers(u64);

impl Numbers {
    const fn only(number: u8) -> Self {
        Self(1 << number)
    }

    /// Every `step`th number from 0 to `last`.
    fn every(step: u8, last: u8) -> Self {
        let numbers = (0..=last).step_by(step.into());
        Self(numbers.fold(0, |numbers, number| numbers | 1 << number))
    }

    /// The numbers from 0 to `last` that a pattern names: one of them
    /// (`5` or `05`), every nth (`/5`, and `*/5` as cron has it), or all
    /// (`*`).
    pub fn of_pattern(pattern: &str, last: u8) -> Option<Self> {
        let number = |digits: &str| -> Option<u8> {
            let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
            let number: u8 = digits.parse().ok().filter(|_| is_number)?;
            (number <= last).then_some(number)
        };
        if pattern == "*" {
            return Some(Self::every(1, last));
        }
        let step = pattern.strip_prefix('*').unwrap_or(pattern);
        step.strip_prefix('/').map_or_else(
            || number(pattern).map(Self::only),
            |step| {
                let step = number(step).filter(|step| *step > 0)?;
                Some(Self::every(step, last))
            },
        )
    }

    const fn has(self, number: u8) -> bool {
        number < 64 && self.0 >> number & 1 == 1
    }

    /// The first of them that is not smaller than `least`.
    fn at_least(self, least: u8) -> Option<u8> {
        (least..64).find(|number| self.has(*number))
    }
}

/// The seconds in which a clock shows certain hours, minutes and seconds on
/// certain days of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    days: Numbers,
    hours: Numbers,
    minutes: Numbers,
    seconds: Numbers,
}

impl Times {
    /// `time` on each of `days`.
    pub fn at(time: Time, days: &[Weekday]) -> Self {
        let numbers = (0..).zip(Weekday::ALL);
        let days = numbers.filter(|(_, day)| days.contains(day));
        Self {
            days: Numbers(days.fold(0, |days, (number, _)| days | 1 << number)),
            hours: Numbers::only(time.hour()),
            minutes: Numbers::only(time.minute()),
            seconds: Numbers::only(time.second()),
        }
    }

    /// Every day, whenever each hand points to one of its numbers.
    pub fn every_day(hours: Numbers, minutes: Numbers, seconds: Numbers) -> Self {
        Self {
            days: Numbers::every(1, 6),
            hours,
            minutes,
            seconds,
        }
    }

    /// Whether a clock that shows `moment` shows one of these times.
    pub const fn contain(&self, moment: OffsetDateTime) -> bool {
        self.days.has(moment.weekday().number_days_from_monday())
            && self.hours.has(moment.hour())
            && self.minutes.has(moment.minute())
            && self.seconds.has(moment.second())
    }

    /// The first second from the one of `moment` on in which the clocks in
    /// `zone` show one of these times.
    ///
    /// A time that is left out when the clocks are turned in spring does not
    /// come on that day, and one that they show twice in autumn comes twice.
    /// It is what `find_next_time_expression_time` finds (`util/dt.py`,
    /// release 2026.5.2), from another side: that one looks for a time on the
    /// clock and then asks whether it exists, this one follows the clock from
    /// one turn to the next.
    pub(super) fn next(&self, moment: OffsetDateTime, zone: &Zone) -> Option<OffsetDateTime> {
        let mut from = zone.show(moment.replace_nanosecond(0).ok()?);
        loop {
            let found = self.next_shown(from)?;
            match zone.next_turn(from) {
                Some(turn) if turn <= found => from = zone.show(turn),
                _ => return Some(found),
            }
        }
    }

    /// The same for a clock that nobody turns.
    fn next_shown(&self, from: OffsetDateTime) -> Option<OffsetDateTime> {
        let (mut day, mut earliest) = (from.date(), from.time());
        // The same day of the week counts twice: what is over today comes
        // again in a week.
        for _ in 0..=Weekday::ALL.len() {
            if self.days.has(day.weekday().number_days_from_monday()) {
                if let Some(time) = self.on_a_day(earliest) {
                    return Some(day.with_time(time).assume_offset(from.offset()));
                }
            }
            day = day.next_day()?;
            earliest = Time::MIDNIGHT;
        }
        None
    }

    /// The first of them on a day that is not before `earliest`.
    fn on_a_day(&self, earliest: Time) -> Option<Time> {
        let (hour, minute, second) = earliest.as_hms();
        let (first_minute, first_second) = (self.minutes.at_least(0)?, self.seconds.at_least(0)?);
        let in_this_minute = || {
            let second = self.seconds.at_least(second)?;
            Some((hour, minute, second))
        };
        let in_this_hour = || Some((hour, self.minutes.at_least(minute + 1)?, first_second));
        let later = || Some((self.hours.at_least(hour + 1)?, first_minute, first_second));
        let (hour, minute, second) = in_this_minute()
            .filter(|_| self.hours.has(hour) && self.minutes.has(minute))
            .or_else(|| in_this_hour().filter(|_| self.hours.has(hour)))
            .or_else(later)?;
        Time::from_hms(hour, minute, second).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::zone::UnknownZone;
    use proptest::prelude::*;
    use proptest::sample::select;
    use std::iter::successors;
    use time::Duration;
    use time::macros::{datetime, time};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// With summer time and without, turned by an hour and by half of one, at
    /// night, at midnight, and around a month that moves through the year.
    const ZONES: [&str; 9] = [
        "Europe/Istanbul",
        "Europe/Berlin",
        "America/New_York",
        "Asia/Kathmandu",
        "Australia/Lord_Howe",
        "America/Havana",
        "Asia/Beirut",
        "Africa/Casablanca",
        "UTC",
    ];

    #[test]
    fn times_of_day() {
        for (text, expected) in [
            ("07:05", Some(time!(7:05))),
            ("7:05", Some(time!(7:05))),
            ("7:5", Some(time!(7:05))),
            (" 07:05:09 ", Some(time!(7:05:09))),
            ("00:00", Some(time!(0:00))),
            ("23:59:59", Some(time!(23:59:59))),
            ("24:00", None),
            ("07:60", None),
            ("07:05:60", None),
            ("07", None),
            ("07:", None),
            (":05", None),
            ("007:05", None),
            ("+7:05", None),
            ("07:05:09.5", None),
            ("07:05:09:00", None),
            ("", None),
        ] {
            assert_eq!(time_of_day(text), expected, "{text}");
        }
    }

    #[test]
    fn patterns() {
        let numbers = |pattern: &str| -> Option<Vec<u8>> {
            let numbers = Numbers::of_pattern(pattern, LAST_HOUR)?;
            Some((0..64).filter(|number| numbers.has(*number)).collect())
        };
        assert_eq!(numbers("7"), Some(vec![7]));
        assert_eq!(numbers("07"), Some(vec![7]));
        assert_eq!(numbers("0"), Some(vec![0]));
        assert_eq!(numbers("23"), Some(vec![23]));
        assert_eq!(numbers("/9"), Some(vec![0, 9, 18]));
        assert_eq!(numbers("*/9"), Some(vec![0, 9, 18]));
        assert_eq!(numbers("/23"), Some(vec![0, 23]));
        assert_eq!(numbers("*"), Some((0..24).collect()));
        for bad in [
            "24", "/24", "/0", "*/0", "/", "*/", "**", "", " 7", "+7", "-7", "7,8", "a",
        ] {
            assert_eq!(numbers(bad), None, "{bad}");
        }
    }

    /// On Lord Howe Island the clocks are turned by half an hour, and in
    /// Havana at midnight, so that one day of the year begins at one.
    ///
    /// Here and in all tests in which a clock is turned that is a turn of the
    /// past. What governments want to do next year they can still change, and
    /// then a computer with newer time zone files has another answer.
    #[test]
    fn turns_that_are_not_an_hour_at_night() -> TestResult {
        let next = |zone: &str, time: Time, from: OffsetDateTime| -> Result<_, UnknownZone> {
            Ok(Times::at(time, &Weekday::ALL).next(from, &Zone::named(zone)?))
        };
        let island = "Australia/Lord_Howe";
        for (time, from, expected) in [
            (
                time!(1:45),
                datetime!(2021-04-04 1:40 +11),
                datetime!(2021-04-04 1:45 +11),
            ),
            (
                time!(1:45),
                datetime!(2021-04-04 1:46 +11),
                datetime!(2021-04-04 1:45 +10:30),
            ),
            (
                time!(1:45),
                datetime!(2021-04-04 1:46 +10:30),
                datetime!(2021-04-05 1:45 +10:30),
            ),
            (
                time!(2:15),
                datetime!(2021-10-03 1:59 +10:30),
                datetime!(2021-10-04 2:15 +11),
            ),
            (
                time!(2:30),
                datetime!(2021-10-03 1:59 +10:30),
                datetime!(2021-10-03 2:30 +11),
            ),
        ] {
            assert_eq!(
                next(island, time, from)?,
                Some(expected),
                "{time} from {from}"
            );
        }
        let havana = "America/Havana";
        let evening = datetime!(2021-03-13 20:00 -5);
        assert_eq!(
            next(havana, time!(0:00), evening)?,
            Some(datetime!(2021-03-15 0:00 -4))
        );
        assert_eq!(
            next(havana, time!(1:00), evening)?,
            Some(datetime!(2021-03-14 1:00 -4))
        );
        Ok(())
    }

    #[test]
    fn without_a_day_there_is_no_next_time() -> TestResult {
        let never = Times::at(time!(7:00), &[]);
        let berlin = Zone::named("Europe/Berlin")?;
        assert_eq!(never.next(datetime!(2026-12-24 0:00 UTC), &berlin), None);
        Ok(())
    }

    /// The end of the calendar is no reason to panic.
    #[test]
    fn the_last_evening() -> TestResult {
        let berlin = Zone::named("Europe/Berlin")?;
        let seven = Times::at(time!(7:00), &Weekday::ALL);
        assert_eq!(seven.next(datetime!(9999-12-31 23:00 UTC), &berlin), None);
        Ok(())
    }

    /// Hours, minutes and days, each as numbers that count.
    fn numbers(last: u8) -> impl Strategy<Value = Numbers> {
        prop_oneof![
            (0..=last).prop_map(Numbers::only),
            (1..=last).prop_map(move |step| Numbers::every(step, last)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        /// What is found is what somebody finds who watches the clock, minute
        /// by minute, on the days around a turn.
        #[test]
        fn the_next_time_is_the_first_one_the_clock_shows(
            zone in select(ZONES.as_slice()),
            turn in 0_usize..6,
            from in -90_000_i64..90_000,
            hours in numbers(LAST_HOUR),
            minutes in numbers(LAST_MINUTE),
        ) {
            let zone = Zone::named(zone).map_err(|e| TestCaseError::fail(e.to_string()))?;
            let start = datetime!(2026-06-01 0:00 UTC);
            let mut turns = successors(zone.next_turn(start), |turn| zone.next_turn(*turn));
            let from = turns.nth(turn).unwrap_or(start) + Duration::seconds(from);
            let times = Times::every_day(hours, minutes, Numbers::only(0));

            let found = times.next(from, &zone);
            let to_the_minute = (60 - i64::from(from.second())) % 60;
            let first = from + Duration::seconds(to_the_minute);
            let watched = (0..3 * 24 * 60)
                .map(|minute| zone.show(first + Duration::minutes(minute)))
                .find(|moment| times.contain(*moment));
            prop_assert!(watched.is_some());
            prop_assert_eq!(found, watched);
            // It is written the way the clock shows it.
            let offset = OffsetDateTime::offset;
            prop_assert_eq!(found.map(offset), watched.map(offset));
        }

        /// The same second by second, for all three hands.
        #[test]
        fn the_next_second_is_the_first_one_the_clock_shows(
            before in 0_i64..600,
            minutes in numbers(LAST_MINUTE),
            seconds in numbers(LAST_MINUTE),
        ) {
            let berlin = Zone::named("Europe/Berlin").map_err(|e| TestCaseError::fail(e.to_string()))?;
            let from = datetime!(2021-10-31 3:00 +2) - Duration::seconds(before);
            let times = Times::every_day(Numbers::every(1, LAST_HOUR), minutes, seconds);
            let watched = (0..2 * 60 * 60)
                .map(|second| berlin.show(from + Duration::seconds(second)))
                .find(|moment| times.contain(*moment));
            prop_assert_eq!(times.next(from, &berlin), watched);
        }
    }
}

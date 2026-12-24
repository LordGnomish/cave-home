// SPDX-License-Identifier: Apache-2.0
//! When a day of the household begins, and what is counted since then.

use cave_home_energy::day::{Calendar, Counter, Day, DaySums};
use cave_home_hub::TestClock;
use std::collections::BTreeMap;
use time::OffsetDateTime;
use time::macros::datetime;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn day(zone: &str, moment: OffsetDateTime, later: i32) -> Result<Day, Box<dyn std::error::Error>> {
    let clock = TestClock::at(moment).clock().in_zone(zone)?;
    let day = Calendar::of(&clock).day(moment, later);
    day.ok_or_else(|| "there is no such day".into())
}

#[test]
fn a_day_begins_at_midnight_in_the_house() -> TestResult {
    let evening = datetime!(2021-06-01 22:30 UTC);
    let istanbul = day("Europe/Istanbul", evening, 0)?;
    assert_eq!(istanbul.start, datetime!(2021-06-02 00:00 +3));
    assert_eq!(istanbul.start.offset().whole_hours(), 3);
    assert_eq!(istanbul.end, datetime!(2021-06-03 00:00 +3));
    let tomorrow = day("Europe/Istanbul", evening, 1)?;
    assert_eq!(tomorrow.start, istanbul.end);
    assert_eq!(
        day("UTC", evening, 0)?.start,
        datetime!(2021-06-01 00:00 UTC)
    );
    Ok(())
}

#[test]
fn a_day_on_which_the_clocks_are_turned_is_shorter_or_longer() -> TestResult {
    let hours = |date| day("Europe/Berlin", date, 0).map(|day| day.hours().count());
    assert_eq!(hours(datetime!(2021-03-28 12:00 UTC))?, 23);
    assert_eq!(hours(datetime!(2021-10-31 12:00 UTC))?, 25);
    assert_eq!(hours(datetime!(2021-06-01 12:00 UTC))?, 24);
    // In Havana the day before had no midnight at its end.
    let havana = day("America/Havana", datetime!(2021-03-14 12:00 UTC), 0)?;
    assert_eq!(havana.start, datetime!(2021-03-14 01:00 -4));
    Ok(())
}

#[test]
fn a_counter_that_begins_again_goes_on_from_there() {
    let now = datetime!(2021-06-01 12:00 UTC);
    let mut counter = Counter::from(100.0, now);
    let mut hear = |values: &[f64]| {
        for value in values {
            counter.hear(*value, now);
        }
        counter.sum()
    };
    assert!((hear(&[101.0, 104.0]) - 4.0).abs() < 1e-9);
    assert!((hear(&[0.0, 0.5, 2.0]) - 6.0).abs() < 1e-9);
    // A little less than before is an error of the meter, and so is less than
    // nothing.
    assert!((hear(&[1.9, -3.0, 2.5]) - 6.5).abs() < 1e-9);
    // Nine tenths is still a little less.
    let mut counter = Counter::from(0.0, now);
    counter.hear(10.0, now);
    counter.hear(9.0, now);
    assert!((counter.sum() - 10.0).abs() < 1e-9);
    counter.hear(8.9, now);
    assert!((counter.sum() - 18.9).abs() < 1e-9);
}

const ONE: &str = "sensor.one";
const TWO: &str = "sensor.two";

/// The counters, and the days of June 2021 in UTC.
struct Meters(DaySums);

impl Meters {
    fn say(&mut self, now: OffsetDateTime, one: Option<f64>, two: Option<f64>) -> TestResult {
        let values = BTreeMap::from([(ONE.to_owned(), one), (TWO.to_owned(), two)]);
        self.0.hear(now, &day("UTC", now, 0)?, &values);
        Ok(())
    }

    /// Since when they count, and what they have counted.
    fn counted(&self, now: OffsetDateTime) -> Result<String, Box<dyn std::error::Error>> {
        let began = self.0.began(&day("UTC", now, 0)?);
        let sum = |name| self.0.sum(name).unwrap_or(f64::NAN);
        let began = began.map(|began| format!("{:02}:{:02}", began.hour(), began.minute()));
        Ok(format!("{began:?} {:.1} {:.1}", sum(ONE), sum(TWO)))
    }
}

#[test]
fn a_new_day_begins_at_midnight_with_what_was_said_last() -> TestResult {
    let mut meters = Meters(DaySums::default());
    let start = datetime!(2021-06-01 15:00 UTC);
    meters.say(start, Some(10.0), None)?;
    assert_eq!(meters.counted(start)?, "None NaN NaN");
    meters.say(datetime!(2021-06-01 15:10 UTC), Some(12.0), Some(50.0))?;
    let evening = datetime!(2021-06-01 23:59 UTC);
    meters.say(evening, Some(14.0), Some(51.0))?;
    assert_eq!(meters.counted(evening)?, "Some(\"15:10\") 2.0 1.0");
    let midnight = datetime!(2021-06-02 00:01 UTC);
    assert_eq!(meters.counted(midnight)?.split(' ').next(), Some("None"));
    // The first one begins again at 0 every night.
    meters.say(midnight, Some(0.0), Some(51.5))?;
    assert_eq!(meters.counted(midnight)?, "Some(\"00:00\") 0.0 0.5");
    // Or it has counted a little already when it is heard first.
    meters.say(datetime!(2021-06-02 23:59 UTC), Some(9.0), Some(52.0))?;
    let next = datetime!(2021-06-03 00:02 UTC);
    meters.say(next, Some(0.3), Some(52.0))?;
    assert_eq!(meters.counted(next)?, "Some(\"00:00\") 0.3 0.0");
    Ok(())
}

#[test]
fn a_counter_that_was_away_makes_up_for_it_on_the_same_day_only() -> TestResult {
    let mut meters = Meters(DaySums::default());
    meters.say(datetime!(2021-06-01 08:00 UTC), Some(10.0), Some(50.0))?;
    meters.say(datetime!(2021-06-01 09:00 UTC), Some(11.0), None)?;
    let noon = datetime!(2021-06-01 12:00 UTC);
    meters.say(noon, Some(12.0), Some(55.0))?;
    assert_eq!(meters.counted(noon)?, "Some(\"08:00\") 2.0 5.0");
    // From ten in the evening to seven in the morning nobody knows.
    meters.say(datetime!(2021-06-01 22:00 UTC), Some(13.0), Some(56.0))?;
    meters.say(datetime!(2021-06-02 00:00 UTC), Some(14.0), None)?;
    let morning = datetime!(2021-06-02 07:00 UTC);
    assert_eq!(meters.counted(morning)?.split(' ').next(), Some("None"));
    meters.say(morning, Some(15.0), Some(60.0))?;
    meters.say(datetime!(2021-06-02 08:00 UTC), Some(16.0), Some(63.0))?;
    assert_eq!(meters.counted(morning)?, "Some(\"07:00\") 1.0 3.0");
    Ok(())
}

/// A small computer without a battery starts with a clock that is wrong.
#[test]
fn a_clock_that_is_set_back_begins_anew() -> TestResult {
    let mut meters = Meters(DaySums::default());
    meters.say(datetime!(2021-06-05 08:00 UTC), Some(10.0), Some(50.0))?;
    let earlier = datetime!(2021-06-01 08:00 UTC);
    meters.say(earlier, Some(11.0), Some(51.0))?;
    assert_eq!(meters.counted(earlier)?, "Some(\"08:00\") 0.0 0.0");
    // A few seconds on the same day are no reason to forget it.
    meters.say(datetime!(2021-06-01 10:00:10 UTC), Some(13.0), Some(52.0))?;
    let corrected = datetime!(2021-06-01 10:00:05 UTC);
    meters.say(corrected, Some(13.5), Some(52.0))?;
    assert_eq!(meters.counted(corrected)?, "Some(\"08:00\") 2.5 1.0");
    // From midnight into the day before.
    let midnight = datetime!(2021-06-03 00:00 UTC);
    meters.say(midnight, Some(20.0), Some(60.0))?;
    let before = datetime!(2021-06-02 23:00 UTC);
    meters.say(before, Some(21.0), Some(61.0))?;
    assert_eq!(meters.counted(before)?, "Some(\"23:00\") 0.0 0.0");
    Ok(())
}

/// The household names another counter.
#[test]
fn other_counters_begin_anew() -> TestResult {
    let mut sums = DaySums::default();
    let noon = datetime!(2021-06-01 12:00 UTC);
    let day = day("UTC", noon, 0)?;
    let mut hear = |now, name: &str, value| {
        let values = BTreeMap::from([(name.to_owned(), Some(value))]);
        sums.hear(now, &day, &values);
        (sums.began(&day), sums.sum(name))
    };
    assert_eq!(hear(noon, ONE, 5.0), (Some(noon), Some(0.0)));
    let later = datetime!(2021-06-01 13:00 UTC);
    assert_eq!(hear(later, TWO, 7.0), (Some(later), Some(0.0)));
    Ok(())
}

/// An inverter says 0 in the evening, and its number again later.
#[test]
fn a_counter_that_is_0_for_a_while_has_not_counted_its_whole_life() {
    let evening = datetime!(2021-06-01 21:00 UTC);
    let mut counter = Counter::from(16_000.0, evening);
    for (value, sum) in [
        (16_010.0, 10.0),
        (0.0, 10.0),
        (16_010.0, 10.0),
        (16_011.0, 11.0),
    ] {
        counter.hear(value, evening);
        assert!(
            (counter.sum() - sum).abs() < 1e-9,
            "{value}: {}",
            counter.sum()
        );
    }
}

/// The sum of two inverters, of which one is not there for a night.
#[test]
fn a_counter_that_falls_to_a_large_number_has_not_begun_again() {
    let evening = datetime!(2021-06-01 21:00 UTC);
    let mut counter = Counter::from(9000.0, evening);
    for (value, sum) in [
        (9010.0, 10.0),
        (4000.0, 10.0),
        (4000.5, 10.5),
        (9010.5, 10.5),
    ] {
        counter.hear(value, evening);
        assert!(
            (counter.sum() - sum).abs() < 1e-9,
            "{value}: {}",
            counter.sum()
        );
    }
}

/// 20 kWh at once, and 100 more for each hour in which nothing was heard.
#[test]
fn how_much_a_counter_can_have_counted() {
    let noon = datetime!(2021-06-01 12:00 UTC);
    let counted = |more: f64, hours: i64| {
        let mut counter = Counter::from(1000.0, noon);
        counter.hear(1000.0 + more, noon + time::Duration::hours(hours));
        counter.sum()
    };
    for (more, hours, sum) in [
        (19.0, 0, 19.0),
        (21.0, 0, 0.0),
        (219.0, 2, 219.0),
        (221.0, 2, 0.0),
        // The clock was put back in between.
        (19.0, -5, 19.0),
        (21.0, -5, 0.0),
    ] {
        assert!((counted(more, hours) - sum).abs() < 1e-9, "{more} {hours}");
    }
}

/// An inverter is taken out of a sum for good.
#[test]
fn a_counter_that_says_a_little_less_for_good_goes_on_the_next_day() -> TestResult {
    let mut meters = Meters(DaySums::default());
    let noon = datetime!(2021-06-01 12:00 UTC);
    meters.say(noon, Some(30_000.0), Some(50.0))?;
    let evening = datetime!(2021-06-01 23:59 UTC);
    meters.say(evening, Some(28_000.0), Some(50.0))?;
    assert_eq!(meters.counted(evening)?, "Some(\"12:00\") 0.0 0.0");
    let midnight = datetime!(2021-06-02 00:01 UTC);
    meters.say(midnight, Some(28_000.0), Some(50.0))?;
    let next = datetime!(2021-06-02 12:00 UTC);
    meters.say(next, Some(28_012.0), Some(50.5))?;
    assert_eq!(meters.counted(next)?, "Some(\"00:00\") 12.0 0.5");
    Ok(())
}

/// The meter of the grid operator, which tells once a day, is looked at every
/// few seconds all the same.
#[test]
fn a_counter_that_tells_once_a_day_has_counted_all_day() {
    let midnight = datetime!(2021-06-01 00:00 UTC);
    let mut counter = Counter::from(1000.0, midnight);
    for hour in 1..24 {
        counter.hear(1000.0, midnight + time::Duration::hours(hour));
    }
    let next = midnight + time::Duration::hours(24);
    counter.hear(1000.0, next - time::Duration::seconds(10));
    counter.hear(1025.0, next);
    assert!((counter.sum() - 25.0).abs() < 1e-9, "{}", counter.sum());
}

/// It is new, and says 0 for a whole night.
#[test]
fn a_small_counter_that_is_back_where_it_was_has_not_counted_its_life() {
    let evening = datetime!(2021-06-01 21:00 UTC);
    let mut counter = Counter::from(800.0, evening);
    counter.hear(0.0, evening);
    counter.hear(801.0, evening + time::Duration::hours(10));
    assert!(counter.sum().abs() < 1e-9, "{}", counter.sum());
    counter.hear(803.0, evening + time::Duration::hours(11));
    assert!((counter.sum() - 2.0).abs() < 1e-9, "{}", counter.sum());
    // It may be back with a little less, and one that is not back has counted.
    for (value, counted) in [(790.0, 0.0), (25.0, 25.0)] {
        let mut counter = Counter::from(800.0, evening);
        counter.hear(0.0, evening);
        counter.hear(value, evening + time::Duration::hours(10));
        assert!((counter.sum() - counted).abs() < 1e-9, "{}", counter.sum());
    }
    // One that begins again every night comes there step by step.
    let mut counter = Counter::from(30.0, evening);
    for energy in [0.0, 10.0, 20.0, 29.0, 31.0] {
        counter.hear(energy, evening);
    }
    assert!((counter.sum() - 31.0).abs() < 1e-9, "{}", counter.sum());
}

/// An inverter tells what it has made on this day, and is not heard for nine
/// hours of it. That is no counter that is back where it was yesterday.
#[test]
fn a_counter_of_the_day_that_was_not_heard_has_counted() {
    let evening = datetime!(2021-06-01 21:00 UTC);
    let mut counter = Counter::from(60.0, evening);
    counter.hear(0.0, evening + time::Duration::hours(8));
    counter.hear(2.0, evening + time::Duration::hours(11));
    counter.hear(55.0, evening + time::Duration::hours(20));
    assert!((counter.sum() - 55.0).abs() < 1e-9, "{}", counter.sum());
}

/// A file from before has no word of when the counter said something new last.
#[test]
fn a_counter_from_an_older_file_has_a_limit_too() -> TestResult {
    let noon = datetime!(2021-06-01 12:00 UTC);
    let mut older = serde_json::to_value(Counter::from(1000.0, noon))?;
    let fields = older.as_object_mut().ok_or("no fields")?;
    for name in ["changed", "peak"] {
        assert!(fields.remove(name).is_some(), "{name}");
    }
    let mut counter: Counter = serde_json::from_value(older)?;
    counter.hear(5000.0, noon + time::Duration::seconds(10));
    assert!(counter.sum().abs() < 1e-9, "{}", counter.sum());
    counter.hear(5001.0, noon + time::Duration::seconds(20));
    assert!((counter.sum() - 1.0).abs() < 1e-9, "{}", counter.sum());
    Ok(())
}

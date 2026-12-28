// SPDX-License-Identifier: Apache-2.0
//! What a counter has counted hour by hour when it says nonsense for a while, and
//! whether one that says nothing is asleep or gone.

use cave_home_energy::counted::{Heard, Hour, steps};

const HOUR: i64 = 3_600_000;

const fn hour(at: i64, growth: f64, smallest: f64, largest: f64) -> Hour {
    Hour {
        start: at * HOUR,
        known_for: HOUR,
        growth,
        smallest,
        largest,
    }
}

fn is_near(given: &[f64], expected: &[f64]) -> bool {
    let pairs = given.iter().zip(expected);
    given.len() == expected.len() && pairs.into_iter().all(|(a, b)| (a - b).abs() < 1e-9)
}

fn counted(hours: &[Hour]) -> Vec<f64> {
    steps(hours).into_values().collect()
}

#[test]
fn a_counter_that_grows_has_counted_what_it_says() {
    let hours = [hour(0, 0.5, 100.0, 100.5), hour(1, 3.0, 100.5, 103.5)];
    assert!(is_near(&counted(&hours), &[0.5, 3.0]));
    // A new meter begins at 0, after 5234.
    let hours = [hour(0, 0.5, 5233.5, 5234.0), hour(1, 0.7, 0.0, 5234.0)];
    assert!(is_near(&counted(&hours), &[0.5, 0.7]));
}

/// 12345, for ten minutes 0, and 12346: the history has it as a meter that has
/// begun again and counted 12346.
#[test]
fn a_counter_that_says_nothing_for_a_while_has_not_counted_everything_anew() {
    let before = hour(0, 1.0, 12_344.0, 12_345.0);
    let within_the_hour = [before, hour(1, 12_346.0, 0.0, 12_346.0)];
    assert!(is_near(&counted(&within_the_hour), &[1.0, 1.0]));
    // It says 0 over the end of an hour, or for several of them.
    let over_the_end = [
        before,
        hour(1, 0.0, 0.0, 12_345.0),
        hour(2, 12_346.0, 0.0, 12_346.0),
    ];
    assert!(is_near(&counted(&over_the_end), &[1.0, 0.0, 1.0]));
    let long = [
        before,
        hour(1, 0.0, 0.0, 12_345.0),
        hour(2, 0.0, 0.0, 0.0),
        hour(3, 0.0, 0.0, 0.0),
        hour(4, 12_349.0, 0.0, 12_349.0),
        hour(5, 2.0, 12_349.0, 12_351.0),
    ];
    assert!(is_near(&counted(&long), &[1.0, 0.0, 0.0, 0.0, 4.0, 2.0]));
    // It is back with a little less.
    let less = [before, hour(1, 12_340.0, 0.0, 12_340.0)];
    assert!(is_near(&counted(&less), &[1.0, 0.0]));
    // Or it is a new one, that has not come as far as the one before.
    let new = [
        before,
        hour(48, 300.0, 0.0, 300.0),
        hour(49, 301.0, 0.0, 301.0),
    ];
    assert!(is_near(&counted(&new), &[1.0, 300.0, 1.0]));
    // One that may run backwards says so in the one hour and in the other.
    let backwards = [
        before,
        hour(1, -12_345.0, 0.0, 12_345.0),
        hour(2, 12_346.0, 0.0, 12_346.0),
    ];
    assert!(is_near(&counted(&backwards), &[1.0, 0.0, 1.0]));
}

/// Nobody knows what was before the first hour, and what no house can use is no
/// energy.
#[test]
fn a_step_that_cannot_be_is_nothing() {
    let first = [
        hour(0, 12_346.0, 0.0, 12_346.0),
        hour(1, 1.0, 12_346.0, 12_347.0),
    ];
    assert!(is_near(&counted(&first), &[0.0, 1.0]));
    // The device says kWh and not Wh from now on.
    let unit = [
        hour(0, 1.0, 12_344.0, 12_345.0),
        hour(1, 12_345.2, 12_345.0, 12_345_000.0),
        hour(2, 0.4, 12_345.2, 12_345.6),
    ];
    assert!(is_near(&counted(&unit), &[1.0, 0.0, 0.4]));
    assert_eq!(counted(&[]), [] as [f64; 0]);
}

/// The hub was off for two days. What was counted meanwhile belongs to the hour
/// after them, as far as a house can have used it.
#[test]
fn after_a_pause_a_step_may_be_larger() {
    let after = |growth: f64| {
        let largest = 1000.0 + growth;
        [
            hour(0, 1.0, 999.0, 1000.0),
            hour(48, growth, largest, largest),
        ]
    };
    assert!(is_near(&counted(&after(150.0)), &[1.0, 150.0]));
    assert!(is_near(&counted(&after(6000.0)), &[1.0, 0.0]));
}

/// The meter of the grid operator, which tells once a day or once a week, is looked at
/// every minute all the same.
#[test]
fn a_counter_that_tells_seldom_has_counted_all_the_time() {
    let after_a_day = |growth: f64| {
        let mut hours = vec![hour(0, 1.0, 999.0, 1000.0)];
        hours.extend((1..24).map(|at| hour(at, 0.0, 1000.0, 1000.0)));
        hours.push(hour(24, growth, 1000.0, 1000.0 + growth));
        counted(&hours).split_off(23)
    };
    assert!(is_near(&after_a_day(130.0), &[0.0, 130.0]));
    // That is no day of a house, and one that tells each hour has had an hour for it.
    assert!(is_near(&after_a_day(6000.0), &[0.0, 0.0]));
    let mut hours: Vec<Hour> = (0..24_i32)
        .map(|at| hour(at.into(), 1.0, f64::from(1000 + at), f64::from(1001 + at)))
        .collect();
    hours.push(hour(24, 130.0, 1024.0, 1154.0));
    assert!(is_near(&counted(&hours).split_off(23), &[1.0, 0.0]));
    // One that says 0 all night and is back where it was has not counted all of it.
    let mut night = vec![hour(0, 1.0, 799.0, 800.0), hour(1, 0.0, 0.0, 800.0)];
    night.extend((2..11).map(|at| hour(at, 0.0, 0.0, 0.0)));
    night.push(hour(11, 801.0, 0.0, 801.0));
    assert!(is_near(&counted(&night).split_off(10), &[0.0, 1.0]));
}

/// Every hour from `from` to `to`, each of them known.
fn known(from: i64, to: i64) -> Vec<Hour> {
    (from..to).map(|at| hour(at, 0.1, 1.0, 1.1)).collect()
}

const MINUTE: i64 = 60_000;

#[test]
fn a_device_that_speaks_is_heard() {
    let hours = known(0, 60);
    let at = |hours_later: i64, minutes: i64| (60 + hours_later) * HOUR + minutes * MINUTE;
    assert_eq!(Heard::of(&hours, at(0, 5)), Heard::Now);
    // A new start of the hub, or of the device.
    assert_eq!(Heard::of(&hours, at(0, 59)), Heard::Now);
    assert_eq!(Heard::of(&hours, at(1, 1)), Heard::Last(60 * HOUR));
    assert_eq!(Heard::of(&[], at(0, 0)), Heard::Never);
}

/// An inverter that sleeps from 21 to 6 o'clock.
#[test]
fn a_device_that_is_away_every_night_is_asleep() {
    let mut hours = [known(6, 21), known(30, 45)].concat();
    let at = |day: i64, clock: i64| (day * 24 + clock) * HOUR;
    for (day, clock) in [(1, 23), (2, 0), (2, 5), (2, 7)] {
        assert_eq!(
            Heard::of(&hours, at(day, clock)),
            Heard::Asleep,
            "{day} {clock}"
        );
    }
    // It should be awake by now.
    assert_eq!(Heard::of(&hours, at(2, 9)), Heard::Last(at(1, 21)));
    // It goes to bed a little earlier today, or the clock was changed.
    hours.truncate(hours.len() - 1);
    assert_eq!(Heard::of(&hours, at(1, 23)), Heard::Asleep);
    // Somebody has switched it off at ten in the morning: that is no night, also
    // not when the evening comes.
    hours.truncate(15 + 4);
    for clock in [12, 18, 23] {
        assert_eq!(
            Heard::of(&hours, at(1, clock)),
            Heard::Last(at(1, 10)),
            "{clock}"
        );
    }
    // Nobody knows yet what it does at night.
    assert_eq!(Heard::of(&known(6, 21), at(0, 23)), Heard::Last(at(0, 21)));
}

/// It was heard in a part of the hour only.
#[test]
fn an_hour_ends_when_the_device_was_heard_last() {
    let mut hours = known(0, 11);
    if let Some(last) = hours.last_mut() {
        last.known_for = 5 * MINUTE;
    }
    let ten = 10 * HOUR + 5 * MINUTE;
    assert_eq!(Heard::of(&hours, 12 * HOUR), Heard::Last(ten));
}

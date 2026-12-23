// SPDX-License-Identifier: Apache-2.0
//! The condition `time`: hours and days as the clock of the home shows them
//! (`time` in `helpers/condition.py`, release 2026.5.2).

use std::sync::Arc;

use cave_home_automation::automation::{Condition, Weekday};
use cave_home_automation::clock::TestClock;
use cave_home_automation::{InMemoryEventBus, StateMachine};
use time::OffsetDateTime;
use time::macros::datetime;

use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

fn between(after: Option<&str>, before: Option<&str>) -> Condition {
    Condition::Time {
        after: after.map(Into::into),
        before: before.map(Into::into),
    }
}

/// Whether `condition` is met in a home in `zone` at `moment`.
fn is_met(
    condition: &Condition,
    zone: &str,
    moment: OffsetDateTime,
) -> Result<bool, Box<dyn std::error::Error>> {
    let clock = TestClock::at(moment).clock().in_zone(zone)?;
    let states = StateMachine::with_clock(Arc::new(InMemoryEventBus::new()), clock);
    Ok(condition.evaluate(&Arc::new(states))?)
}

#[track_caller]
fn check(condition: &Condition, zone: &str, moments: &[(OffsetDateTime, bool)]) -> TestResult {
    for (moment, met) in moments {
        assert_eq!(
            is_met(condition, zone, *moment)?,
            *met,
            "{condition:?} in {zone} at {moment}"
        );
    }
    Ok(())
}

/// The shutters stay down until a quarter past seven, wherever the home is.
#[test]
fn hours_are_those_of_the_home() -> TestResult {
    let shutters = between(Some("07:15"), Some("20:40:30"));
    check(
        &shutters,
        "Europe/Istanbul",
        &[
            (datetime!(2026-12-23 7:14:59 +3), false),
            (datetime!(2026-12-23 7:15:00 +3), true),
            (datetime!(2026-12-23 20:40:29.999 +3), true),
            (datetime!(2026-12-23 20:40:30 +3), false),
            // Eight in the morning and ten at night; it is five and seven in
            // Greenwich then.
            (datetime!(2026-12-23 5:00:00 UTC), true),
            (datetime!(2026-12-23 19:00:00 UTC), false),
        ],
    )?;
    check(
        &shutters,
        "Asia/Kathmandu",
        &[
            (datetime!(2026-12-23 1:29:59 UTC), false),
            (datetime!(2026-12-23 1:30:00 UTC), true),
            (datetime!(2026-12-23 14:55:29 UTC), true),
            (datetime!(2026-12-23 14:55:30 UTC), false),
        ],
    )?;
    check(
        &shutters,
        "America/New_York",
        &[
            // The same hours on the clock in winter and in summer.
            (datetime!(2021-01-15 12:14:59 UTC), false),
            (datetime!(2021-01-15 12:15:00 UTC), true),
            (datetime!(2021-07-15 11:14:59 UTC), false),
            (datetime!(2021-07-15 11:15:00 UTC), true),
        ],
    )
}

/// A night goes on behind midnight, and each half of it is on its own day of
/// the week.
#[test]
fn a_night_has_two_days_of_the_week() -> TestResult {
    let night = between(Some("23:15"), Some("05:40"));
    check(
        &night,
        "Europe/Istanbul",
        &[
            (datetime!(2026-12-24 23:14:59 +3), false),
            (datetime!(2026-12-24 23:15:00 +3), true),
            (datetime!(2026-12-24 23:59:59 +3), true),
            (datetime!(2026-12-25 0:00:00 +3), true),
            (datetime!(2026-12-25 5:39:59 +3), true),
            (datetime!(2026-12-25 5:40:00 +3), false),
        ],
    )?;
    let on = |days: &[Weekday]| Condition::And {
        conditions: vec![
            night.clone(),
            Condition::Weekday {
                weekday: days.to_vec(),
            },
        ],
    };
    // 24 December 2026 is a Thursday.
    check(
        &on(&[Weekday::Thu]),
        "Europe/Istanbul",
        &[
            (datetime!(2026-12-24 0:30:00 +3), true),
            (datetime!(2026-12-24 23:59:59 +3), true),
            (datetime!(2026-12-25 0:00:00 +3), false),
        ],
    )?;
    check(
        &on(&[Weekday::Fri, Weekday::Sun]),
        "Europe/Istanbul",
        &[
            (datetime!(2026-12-24 23:59:59 +3), false),
            // Still Thursday in Greenwich.
            (datetime!(2026-12-24 21:00:00 UTC), true),
            (datetime!(2026-12-26 0:00:00 +3), false),
            (datetime!(2026-12-27 0:00:00 +3), true),
        ],
    )
}

/// From midnight on, or up to it, or the whole day. With two equal bounds no
/// time is left out: the end of the window is its beginning on the next day.
#[test]
fn one_bound_and_two_equal_bounds() -> TestResult {
    let early = datetime!(2026-12-23 0:00:00 UTC);
    let noon = datetime!(2026-12-23 12:00:00 UTC);
    let late = datetime!(2026-12-23 23:59:59 UTC);
    for (after, before, expected) in [
        (Some("12:00"), None, [false, true, true]),
        (None, Some("12:00"), [true, false, false]),
        (Some("00:00"), None, [true, true, true]),
        (None, Some("00:00"), [true, true, true]),
        (Some("12:00"), Some("12:00:00"), [true, true, true]),
        (Some("00:00"), Some("00:00"), [true, true, true]),
        (None, None, [true, true, true]),
    ] {
        let window = between(after, before);
        let moments = [early, noon, late];
        let expected: Vec<_> = moments.into_iter().zip(expected).collect();
        check(&window, "UTC", &expected)?;
    }
    Ok(())
}

/// On the two days on which the clocks are turned a window is what the clock
/// shows: the hour that is left out is in none, the one that comes twice is
/// in both times.
#[test]
fn hours_on_the_days_the_clocks_are_turned() -> TestResult {
    let early = between(Some("02:20"), Some("02:50"));
    let late = between(Some("02:20"), None);
    let spring = [
        (datetime!(2021-03-28 1:59:59 +1), false, false),
        (datetime!(2021-03-28 3:00:00 +2), false, true),
        (datetime!(2021-03-28 3:20:00 +2), false, true),
    ];
    let autumn = [
        (datetime!(2021-10-31 2:19:59 +2), false, false),
        (datetime!(2021-10-31 2:20:00 +2), true, true),
        (datetime!(2021-10-31 2:50:00 +2), false, true),
        (datetime!(2021-10-31 2:00:00 +1), false, false),
        (datetime!(2021-10-31 2:20:00 +1), true, true),
        (datetime!(2021-10-31 2:50:00 +1), false, true),
    ];
    for (moment, in_early, in_late) in spring.into_iter().chain(autumn) {
        check(&early, "Europe/Berlin", &[(moment, in_early)])?;
        check(&late, "Europe/Berlin", &[(moment, in_late)])?;
    }
    Ok(())
}

#[test]
fn a_time_that_is_none_is_no_answer() -> TestResult {
    for bad in [
        "24:00", "12:60", "12:00:60", "7", "noon", "12:00:xx", "1:2:3:4",
    ] {
        for window in [between(Some(bad), None), between(None, Some(bad))] {
            let answer = is_met(&window, "UTC", datetime!(2026-12-23 12:00 UTC));
            let error = answer.err().ok_or(bad)?.to_string();
            assert!(error.ends_with(&format!(": {bad}")), "{error}");
        }
    }
    Ok(())
}

/// Somebody passes the sensor in the hall: at night, on a working day, the
/// lamp stays small.
#[tokio::test(start_paused = true)]
async fn a_rule_looks_at_the_clock_of_the_home() -> TestResult {
    let start = datetime!(2026-12-23 22:58:00 +3);
    let mut home = Home::at(start, "Europe/Istanbul", &["light.dim"])?;
    let conditions = vec![
        between(Some("23:00"), Some("06:10")),
        Condition::Weekday {
            weekday: vec![Weekday::Wed],
        },
    ];
    let motion = "binary_sensor.hall";
    home.add(rule(
        "hall",
        vec![becomes_on(motion)],
        conditions,
        vec![call("light", "dim")],
    ))?;
    for (minutes, called) in [(0, false), (3, true), (60, false)] {
        home.wait(minutes * 60).await;
        home.set(motion, "off")?;
        home.set(motion, "on")?;
        let expected: &[&str] = if called { &["light.dim"] } else { &NOTHING };
        assert_eq!(home.called().await, expected, "{minutes} minutes later");
    }
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! Rules by the clock: when they run, on every day of the year and on the two
//! on which the clocks are turned, and when somebody sets the clock.
//!
//! The behaviour is that of `components/homeassistant/triggers/time.py`,
//! `time_pattern.py` and `helpers/event.py` of release 2026.5.2.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cave_home_automation::automation::{Action, Condition, Trigger, Weekday};
use cave_home_automation::clock::{Clock, TestClock};
use cave_home_automation::rules::from_text;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::runtime::Handle;

use crate::support::{Home, NOTHING, Shop, TestResult, becomes_on, call, rule};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

fn at(time: &str) -> Trigger {
    Trigger::Time { at: time.into() }
}

fn on(weekday: &[Weekday], time: &str) -> Trigger {
    Trigger::Weekly {
        at: time.into(),
        weekday: weekday.to_vec(),
    }
}

/// `hours`, `minutes` and `seconds`, with `-` for one that is not given.
fn pattern(units: [&str; 3]) -> Trigger {
    let [hours, minutes, seconds] = units.map(|unit| (unit != "-").then(|| unit.to_owned()));
    Trigger::TimePattern {
        hours,
        minutes,
        seconds,
    }
}

/// A home in `zone` at `start` whose rule `hens` has `triggers` and opens the
/// hen house.
fn hens(
    start: OffsetDateTime,
    zone: &str,
    triggers: Vec<Trigger>,
) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::at(start, zone, &["cover.open"])?;
    let open = vec![call("cover", "open")];
    home.add(rule("hens", triggers, vec![], open))?;
    Ok(home)
}

/// "At seven" is the second in which the clock of the home shows seven, once
/// a day.
#[tokio::test(start_paused = true)]
async fn a_rule_runs_at_its_time_and_not_again() -> TestResult {
    for (zone, start, expected) in [
        (
            "Europe/Istanbul",
            datetime!(2026-12-24 6:59:58 +3),
            "2026-12-24 07:00:00 +03:00",
        ),
        (
            "Asia/Kathmandu",
            datetime!(2026-12-24 1:14:58 UTC),
            "2026-12-24 07:00:00 +05:45",
        ),
        (
            "America/New_York",
            datetime!(2026-12-24 11:59:58 UTC),
            "2026-12-24 07:00:00 -05:00",
        ),
    ] {
        let mut home = hens(start, zone, vec![at("07:00")])?;
        assert_eq!(home.moments(1).await, NOTHING, "a second before");
        assert_eq!(home.moments(1).await, [expected]);
        assert_eq!(home.moments(1).await, NOTHING, "a second after");
        assert_eq!(home.moments(DAY - 2).await, NOTHING, "the rest of the day");
        let next = expected.replace("-24", "-25");
        assert_eq!(home.moments(1).await, [next]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_time_can_have_seconds_and_there_can_be_several() -> TestResult {
    let start = datetime!(2026-12-24 6:00:00 +3);
    let times = vec![at("19:30:15"), at("7:05"), at("07:05:01")];
    let mut home = hens(start, "Europe/Istanbul", times)?;
    assert_eq!(
        home.moments(DAY).await,
        [
            "2026-12-24 07:05:00 +03:00",
            "2026-12-24 07:05:01 +03:00",
            "2026-12-24 19:30:15 +03:00",
        ]
    );
    Ok(())
}

/// Some days of the week, by the calendar of the home: in Kathmandu Friday
/// begins at a quarter past six on Thursday evening in Greenwich.
#[tokio::test(start_paused = true)]
async fn a_rule_for_some_days_of_the_week() -> TestResult {
    let start = datetime!(2026-12-24 12:00:00 UTC);
    let days = on(&[Weekday::Mon, Weekday::Fri], "00:30");
    let mut home = hens(start, "Asia/Kathmandu", vec![days])?;
    assert_eq!(
        home.moments(8 * DAY).await,
        [
            "2026-12-25 00:30:00 +05:45",
            "2026-12-28 00:30:00 +05:45",
            "2027-01-01 00:30:00 +05:45",
        ]
    );
    Ok(())
}

/// A number, a step or every number for each unit. A unit below one that is
/// given is 0 if it is not given itself, one above is every number.
#[tokio::test(start_paused = true)]
async fn times_that_follow_a_pattern() -> TestResult {
    for (units, seconds, expected) in [
        // Every quarter of an hour.
        (
            ["-", "/15", "-"],
            HOUR,
            &["10:00:00", "10:15:00", "10:30:00", "10:45:00"][..],
        ),
        // Twenty past every hour, with a zero in front or without.
        (["-", "20", "-"], 2 * HOUR, &["10:20:00", "11:20:00"]),
        (["-", "05", "-"], 2 * HOUR, &["10:05:00", "11:05:00"]),
        // Every five hours, counted from midnight.
        (
            ["/5", "-", "-"],
            12 * HOUR,
            &["10:00:00", "15:00:00", "20:00:00"],
        ),
        (["*/6", "-", "-"], 12 * HOUR, &["12:00:00", "18:00:00"]),
        (
            ["12", "/25", "30"],
            5 * HOUR,
            &["12:00:30", "12:25:30", "12:50:30"],
        ),
        (["*", "-", "-"], 2 * HOUR, &["10:00:00", "11:00:00"]),
        (["-", "*", "-"], 2 * MINUTE, &["09:59:00", "10:00:00"]),
        (
            ["-", "-", "/40"],
            2 * MINUTE,
            &["09:58:40", "09:59:00", "09:59:40", "10:00:00"],
        ),
        (["-", "-", "7"], 2 * MINUTE, &["09:59:07", "10:00:07"]),
    ] {
        let start = datetime!(2026-12-24 9:58:30 +1);
        let mut home = hens(start, "Europe/Berlin", vec![pattern(units)])?;
        let moments = home.moments(seconds).await;
        let expected: Vec<String> = expected
            .iter()
            .map(|time| format!("2026-12-24 {time} +01:00"))
            .collect();
        assert_eq!(moments, expected, "{units:?}");
    }
    let start = datetime!(2026-12-24 9:58:30 +1);
    let mut home = hens(start, "Europe/Berlin", vec![pattern(["-", "-", "*"])])?;
    assert_eq!(home.moments(90).await.len(), 91, "every second");
    Ok(())
}

/// Somebody has set up the computer with the time of Greenwich, and puts that
/// right. From this moment on "at seven" is seven on the clock at the wall:
/// what has been by that clock is not made up for, and what is still to come by
/// it comes, also when the rule has run by the other one already.
#[tokio::test(start_paused = true)]
async fn a_rule_goes_by_the_zone_that_somebody_has_put_right() -> TestResult {
    for (zone, expected) in [
        // It is just before half past ten there.
        (
            "Europe/Istanbul",
            [
                "2026-12-24 10:30:00 +03:00",
                "2026-12-24 19:30:00 +03:00",
                "2026-12-25 02:30:00 +03:00",
                "2026-12-25 07:00:00 +03:00",
            ],
        ),
        // It is just before half past two there.
        (
            "America/New_York",
            [
                "2026-12-24 02:30:00 -05:00",
                "2026-12-24 07:00:00 -05:00",
                "2026-12-24 10:30:00 -05:00",
                "2026-12-24 19:30:00 -05:00",
            ],
        ),
    ] {
        let hands = TestClock::at(datetime!(2026-12-24 6:59:58 UTC));
        let clock = hands.clock();
        let mut home = Home::by(clock.clone(), &["cover.open"])?;
        let times = vec![at("2:30"), at("7:00"), at("10:30"), at("19:30")];
        let open = vec![call("cover", "open")];
        home.add(rule("hens", times, vec![], open))?;
        assert_eq!(
            home.moments(30 * MINUTE).await,
            ["2026-12-24 07:00:00 +00:00"]
        );
        hands.set_zone(zone)?;
        assert!(clock.refresh_zone());
        assert_eq!(home.moments(DAY).await, expected, "{zone}");
    }
    Ok(())
}

/// A home that goes by `clock` and opens the hen house `at` the time that the
/// entity with this id says, which is in `state` and these attributes.
fn hens_at_the_time_of(
    (entity, at): (&str, &str),
    state: &str,
    attributes: &Value,
    clock: Clock,
) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::by(clock, &["cover.open"])?;
    let attributes = attributes.as_object().into_iter().flatten();
    let attributes: Vec<(&str, Value)> = attributes
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    home.set_with(entity, state, &attributes)?;
    let text = format!(
        "- id: hens\n  triggers: [{{trigger: time, at: {at}}}]\n  actions: [{{action: \
         cover.open}}]"
    );
    let file = from_text(&text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.add(rule.config)?;
    }
    Ok(home)
}

/// A sensor says when the ferry leaves. That is one moment for everybody,
/// whatever the clock at the wall shows then, also when somebody puts its time
/// zone right in the meantime. What a person has written down is by that clock,
/// also if it has a date.
#[tokio::test(start_paused = true)]
async fn the_moment_that_a_sensor_says_is_the_same_in_every_zone() -> TestResult {
    let ferry = json!({ "device_class": "timestamp" });
    let visit = json!({
        "has_date": true, "year": 2026, "month": 12, "day": 24,
        "has_time": true, "hour": 12, "minute": 30, "second": 0,
    });
    let leaves = "2026-12-24T09:00:00+00:00";
    let early = "{entity_id: sensor.next_ferry, offset: \"-00:10:00\"}";
    for (entity, at, state, attributes, expected) in [
        (
            "sensor.next_ferry",
            "sensor.next_ferry",
            leaves,
            &ferry,
            "2026-12-24 12:00:00 +03:00",
        ),
        (
            "sensor.next_ferry",
            early,
            leaves,
            &ferry,
            "2026-12-24 11:50:00 +03:00",
        ),
        (
            "input_datetime.visit",
            "input_datetime.visit",
            "2026-12-24 12:30:00",
            &visit,
            "2026-12-24 12:30:00 +03:00",
        ),
    ] {
        let hands = TestClock::at(datetime!(2026-12-24 6:30:00 UTC));
        let clock = hands.clock();
        let mut home = hens_at_the_time_of((entity, at), state, attributes, clock.clone())?;
        hands.set_zone("Europe/Istanbul")?;
        assert!(clock.refresh_zone());
        assert_eq!(home.moments(2 * DAY).await, [expected], "{at}");
    }
    Ok(())
}

/// In the night in which the clocks are turned back they show half past two
/// twice, and the ferry leaves once.
#[tokio::test(start_paused = true)]
async fn the_moment_that_a_sensor_says_comes_once() -> TestResult {
    for (state, expected) in [
        ("2026-10-25T00:30:00+00:00", "2026-10-25 02:30:00 +02:00"),
        ("2026-10-25T01:30:00+00:00", "2026-10-25 02:30:00 +01:00"),
    ] {
        let clock = TestClock::at(datetime!(2026-10-24 12:00:00 UTC));
        let clock = clock.clock().in_zone("Europe/Berlin")?;
        let ferry = json!({ "device_class": "timestamp" });
        let entity = "sensor.next_ferry";
        let mut home = hens_at_the_time_of((entity, entity), state, &ferry, clock)?;
        assert_eq!(home.moments(2 * DAY).await, [expected]);
    }
    Ok(())
}

/// In spring an hour is left out. A rule whose time is in it does not run on
/// that day; one that follows a pattern goes on behind it.
#[tokio::test(start_paused = true)]
async fn the_day_with_an_hour_less() -> TestResult {
    let berlin = datetime!(2021-03-28 1:20:00 +1);
    let mut home = hens(berlin, "Europe/Berlin", vec![at("02:30")])?;
    assert_eq!(home.moments(DAY).await, NOTHING);
    assert_eq!(home.moments(DAY).await, ["2021-03-29 02:30:00 +02:00"]);
    let mut home = hens(berlin, "Europe/Berlin", vec![pattern(["-", "/30", "-"])])?;
    assert_eq!(
        home.moments(HOUR).await,
        ["2021-03-28 01:30:00 +01:00", "2021-03-28 03:00:00 +02:00",]
    );
    let new_york = datetime!(2021-03-14 1:20:00 -5);
    let times = vec![at("2:30"), at("3:00")];
    let mut home = hens(new_york, "America/New_York", times)?;
    assert_eq!(home.moments(DAY).await, ["2021-03-14 03:00:00 -04:00"]);
    assert_eq!(
        home.moments(HOUR).await,
        ["2021-03-15 02:30:00 -04:00", "2021-03-15 03:00:00 -04:00"]
    );
    // Istanbul has kept its summer time.
    let istanbul = datetime!(2021-03-28 1:20:00 +3);
    let mut home = hens(istanbul, "Europe/Istanbul", vec![at("02:30")])?;
    assert_eq!(home.moments(DAY).await, ["2021-03-28 02:30:00 +03:00"]);
    Ok(())
}

/// In autumn an hour comes twice, and so does everything in it.
#[tokio::test(start_paused = true)]
async fn the_day_with_an_hour_more() -> TestResult {
    let berlin = datetime!(2021-10-31 1:20:00 +2);
    let mut home = hens(berlin, "Europe/Berlin", vec![at("02:30")])?;
    assert_eq!(
        home.moments(2 * DAY).await,
        [
            "2021-10-31 02:30:00 +02:00",
            "2021-10-31 02:30:00 +01:00",
            "2021-11-01 02:30:00 +01:00",
        ]
    );
    let mut home = hens(berlin, "Europe/Berlin", vec![pattern(["-", "/30", "-"])])?;
    assert_eq!(
        home.moments(3 * HOUR).await,
        [
            "2021-10-31 01:30:00 +02:00",
            "2021-10-31 02:00:00 +02:00",
            "2021-10-31 02:30:00 +02:00",
            "2021-10-31 02:00:00 +01:00",
            "2021-10-31 02:30:00 +01:00",
            "2021-10-31 03:00:00 +01:00",
        ]
    );
    let new_york = datetime!(2021-11-07 0:20:00 -4);
    let sunday = on(&[Weekday::Sun], "01:30");
    let mut home = hens(new_york, "America/New_York", vec![sunday])?;
    assert_eq!(
        home.moments(6 * DAY).await,
        ["2021-11-07 01:30:00 -04:00", "2021-11-07 01:30:00 -05:00",]
    );
    Ok(())
}

/// A home whose clock a test can set, with the rule of the hens at seven.
fn hens_by(hands: &TestClock, triggers: Vec<Trigger>) -> Result<Home, Box<dyn std::error::Error>> {
    let clock = hands.clock().in_zone("Europe/Istanbul")?;
    let mut home = Home::by(clock, &["cover.open"])?;
    let open = vec![call("cover", "open")];
    home.add(rule("hens", triggers, vec![], open))?;
    Ok(home)
}

/// The clock was slow, and the time server puts it right. Nobody tells the
/// rules, and seven is still seven, within a minute.
#[tokio::test(start_paused = true)]
async fn a_clock_that_is_set_forward() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 3:00:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    assert_eq!(home.moments(10 * MINUTE).await, NOTHING);
    hands.set(datetime!(2026-12-24 6:58:30 +3));
    assert_eq!(home.moments(89).await, NOTHING, "it is not seven yet");
    let ran = home.moments(MINUTE).await;
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert!(ran[0].starts_with("2026-12-24 07:00:"), "{ran:?}");
    assert_eq!(home.moments(23 * HOUR).await, NOTHING);
    assert_eq!(home.moments(HOUR).await, ["2026-12-25 07:00:00 +03:00"]);
    Ok(())
}

/// The clock jumps over seven, because somebody sets it or because the
/// computer has slept. Nobody makes up for what a home has missed: the hens
/// are awake long since.
#[tokio::test(start_paused = true)]
async fn what_the_clock_jumps_over_is_not_made_up_for() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 6:30:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00"), pattern(["-", "/20", "-"])])?;
    assert_eq!(home.moments(5 * MINUTE).await, NOTHING);
    hands.set(datetime!(2026-12-24 9:05:00 +3));
    assert_eq!(home.moments(10 * MINUTE).await, NOTHING);
    assert_eq!(
        home.moments(10 * MINUTE).await,
        ["2026-12-24 09:20:00 +03:00"]
    );
    // Both triggers fire at seven, and the rule runs once at a time.
    let next_day = home.moments(DAY).await;
    let at_seven = next_day.iter().filter(|m| m.contains(" 07:00:00"));
    assert_eq!(at_seven.count(), 1, "{next_day:?}");
    assert_eq!(next_day.len(), 3 * 24);
    Ok(())
}

/// A second that the time server takes out of the day must not cost the
/// household its morning.
#[tokio::test(start_paused = true)]
async fn a_small_step_over_the_time_does_not_lose_it() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 6:59:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    assert_eq!(home.moments(59).await, NOTHING);
    hands.set(datetime!(2026-12-24 7:00:02 +3));
    let ran = home.moments(MINUTE).await;
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert_eq!(home.moments(DAY - 2 * MINUTE).await, NOTHING);

    // Also if the timer has looked at the clock a moment before.
    let hands = TestClock::at(datetime!(2026-12-24 6:59:50 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    assert_eq!(home.moments(5).await, NOTHING);
    hands.set(datetime!(2026-12-24 7:00:08 +3));
    let ran = home.moments(MINUTE).await;
    assert_eq!(ran.len(), 1, "{ran:?}");
    Ok(())
}

/// The clock was fast and is set back over seven: the hens are out already.
/// So it is in Home Assistant (`test_periodic_task_clock_rollback` in
/// `tests/helpers/test_event.py`).
#[tokio::test(start_paused = true)]
async fn what_has_run_does_not_run_again_when_the_clock_is_set_back() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 6:30:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    assert_eq!(
        home.moments(40 * MINUTE).await,
        ["2026-12-24 07:00:00 +03:00"]
    );
    hands.set(datetime!(2026-12-24 6:50:00 +3));
    assert_eq!(home.moments(DAY).await, NOTHING);
    assert_eq!(
        home.moments(10 * MINUTE).await,
        ["2026-12-25 07:00:00 +03:00"]
    );

    let hands = TestClock::at(datetime!(2026-12-24 6:30:00 +3));
    let mut home = hens_by(&hands, vec![pattern(["-", "/10", "-"])])?;
    assert_eq!(home.moments(35 * MINUTE).await.len(), 4);
    hands.set(datetime!(2026-12-24 6:42:00 +3));
    assert_eq!(home.moments(20 * MINUTE).await, NOTHING);
    assert_eq!(
        home.moments(20 * MINUTE).await,
        ["2026-12-24 07:10:00 +03:00", "2026-12-24 07:20:00 +03:00"]
    );
    Ok(())
}

/// Set back before the time has come, and after it was jumped over: then it
/// is still to come.
#[tokio::test(start_paused = true)]
async fn what_has_not_run_waits_for_its_time_on_the_new_clock() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 6:55:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    assert_eq!(home.moments(MINUTE).await, NOTHING);
    hands.set(datetime!(2026-12-24 5:00:00 +3));
    assert_eq!(home.moments(HOUR + 59 * MINUTE).await, NOTHING);
    // By a mistake, which is noticed.
    hands.set(datetime!(2026-12-24 12:00:00 +3));
    assert_eq!(home.moments(2 * MINUTE).await, NOTHING);
    hands.set(datetime!(2026-12-24 6:58:00 +3));
    let ran = home.moments(3 * MINUTE).await;
    assert_eq!(ran, ["2026-12-24 07:00:00 +03:00"]);
    Ok(())
}

/// A clock that was wrong by days: what has run by it does not count.
#[tokio::test(start_paused = true)]
async fn a_clock_that_was_days_ahead_starts_anew() -> TestResult {
    let hands = TestClock::at(datetime!(2021-03-01 6:59:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    assert_eq!(home.moments(MINUTE).await, ["2021-03-01 07:00:00 +03:00"]);
    hands.set(datetime!(2026-12-24 6:00:00 +3));
    assert_eq!(home.moments(2 * HOUR).await, ["2026-12-24 07:00:00 +03:00"]);
    Ok(())
}

/// A rule that is made while the clock shows its time is not too late: also
/// in Home Assistant a second is over when the next one begins.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_made_at_its_time_runs() -> TestResult {
    let start = datetime!(2026-12-24 7:00:00.700 +3);
    let mut home = hens(start, "Europe/Istanbul", vec![at("07:00")])?;
    assert_eq!(home.moments(HOUR).await, ["2026-12-24 07:00:00 +03:00"]);
    let start = datetime!(2026-12-24 7:00:01 +3);
    let mut home = hens(start, "Europe/Istanbul", vec![at("07:00")])?;
    assert_eq!(home.moments(HOUR).await, NOTHING);
    Ok(())
}

/// The hen house stays shut in the frost, on a day off, and without a rule.
#[tokio::test(start_paused = true)]
async fn conditions_and_a_rule_that_is_turned_off_or_removed() -> TestResult {
    let start = datetime!(2026-12-24 6:00:00 +3);
    let mut home = Home::at(start, "Europe/Istanbul", &["cover.open"])?;
    let mild = Condition::NumericState {
        entity_id: "sensor.garden_air".into(),
        above: Some(0.0),
        below: None,
    };
    let open = vec![call("cover", "open")];
    home.add(rule("hens", vec![at("07:00")], vec![mild], open))?;
    home.set("sensor.garden_air", "-4")?;
    assert_eq!(home.moments(DAY).await, NOTHING, "frost");
    home.set("sensor.garden_air", "3")?;
    assert_eq!(home.moments(DAY).await, ["2026-12-25 07:00:00 +03:00"]);
    assert!(home.engine.disable("hens"));
    assert_eq!(home.moments(HOUR + MINUTE).await, NOTHING, "turned off");
    assert!(home.engine.enable("hens"));
    assert_eq!(home.moments(HOUR).await, NOTHING, "seven is over");
    assert_eq!(home.moments(DAY).await, ["2026-12-27 07:00:00 +03:00"]);
    home.remove_first();
    assert_eq!(home.moments(2 * DAY).await, NOTHING, "removed");
    Ok(())
}

/// A rule runs once at a time, whatever starts it.
#[tokio::test(start_paused = true)]
async fn a_rule_that_still_runs_at_its_time_does_not_start_again() -> TestResult {
    let start = datetime!(2026-12-24 7:59:00 +3);
    let mut home = Home::at(start, "Europe/Istanbul", &["valve.open", "valve.shut"])?;
    let water = vec![
        call("valve", "open"),
        Action::Delay {
            milliseconds: 25 * MINUTE * 1000,
        },
        call("valve", "shut"),
    ];
    home.add(rule(
        "water",
        vec![pattern(["-", "/10", "-"])],
        vec![],
        water,
    ))?;
    assert_eq!(
        home.moments(HOUR).await,
        [
            "2026-12-24 08:00:00 +03:00",
            "2026-12-24 08:25:00 +03:00",
            "2026-12-24 08:30:00 +03:00",
            "2026-12-24 08:55:00 +03:00",
        ]
    );
    Ok(())
}

/// A thousand rules, each at a time of its own, run at that time, and there
/// is one timer for all of them: no task for each.
#[tokio::test(start_paused = true)]
async fn a_thousand_rules_share_one_timer() -> TestResult {
    let start = datetime!(2026-12-24 0:00:00 +3);
    let mut home = Home::at(start, "Europe/Istanbul", &["light.next"])?;
    let tasks = || Handle::current().metrics().num_alive_tasks();
    let before = tasks();
    // Backwards, so that each new one is due before all others.
    let mut expected = Vec::new();
    for number in (0..1000).rev() {
        let seconds = 30 + number * 83;
        let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let time = format!("{hour:02}:{minute:02}:{second:02}");
        let light = vec![call("light", "next")];
        home.add(rule(&format!("{number}"), vec![at(&time)], vec![], light))?;
        expected.push(format!("2026-12-24 {time} +03:00"));
    }
    assert_eq!(tasks(), before + 1);
    expected.reverse();
    assert_eq!(home.moments(DAY - 1).await, expected);
    assert_eq!(tasks(), before + 1);
    for _ in 0..1000 {
        home.remove_first();
    }
    assert_eq!(home.moments(DAY).await, NOTHING);
    drop(home);
    tokio::task::yield_now().await;
    assert_eq!(tasks(), before, "the timer ends with the home");
    Ok(())
}

/// The timer sleeps for the others when a rule is made that comes before them.
#[tokio::test(start_paused = true)]
async fn a_new_rule_can_be_the_next() -> TestResult {
    let start = datetime!(2026-12-24 6:59:00 +3);
    let mut home = hens(start, "Europe/Istanbul", vec![at("08:30")])?;
    home.wait(10).await;
    let open = vec![call("cover", "open")];
    home.add(rule("early", vec![at("06:59:25")], vec![], open))?;
    assert_eq!(
        home.moments(MINUTE).await,
        ["2026-12-24 06:59:25 +03:00"],
        "at its time, not when the timer looks at the clock again"
    );
    Ok(())
}

/// Several times are over when the timer has its turn: what was due first
/// begins first, whichever rule was made first.
#[tokio::test(start_paused = true)]
async fn rules_that_were_due_in_the_meantime_come_in_their_order() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 3:30:00 UTC));
    let mut home = Home::by(hands.clock(), &["test.late", "test.early"])?;
    for (name, time) in [("late", "05:20"), ("early", "04:10")] {
        let step = vec![call("test", name)];
        home.add(rule(name, vec![at(time)], vec![], step))?;
    }
    hands.pass(Duration::from_secs(2 * HOUR));
    home.wait(1).await;
    assert_eq!(home.called().await, ["test.early", "test.late"]);
    Ok(())
}

/// Rules for the same time begin in the order in which they were made.
#[tokio::test(start_paused = true)]
async fn rules_for_the_same_time_keep_their_order() -> TestResult {
    let start = datetime!(2026-12-24 6:59:00 +3);
    let names = ["test.e", "test.d", "test.c", "test.b", "test.a"];
    let mut home = Home::at(start, "Europe/Istanbul", &names)?;
    for name in names {
        let step = vec![call("test", &name[5..])];
        home.add(rule(name, vec![at("07:00")], vec![], step))?;
    }
    home.wait(2 * MINUTE).await;
    assert_eq!(home.called().await, names);
    Ok(())
}

/// Somebody comes home late: the lamp at the door goes off at the time, not
/// some time after.
#[tokio::test(start_paused = true)]
async fn a_rule_waits_for_a_time_in_the_middle_of_its_steps() -> TestResult {
    let start = datetime!(2026-12-24 22:10:00 +3);
    let mut home = Home::at(start, "Europe/Istanbul", &["light.on", "light.off"])?;
    let steps = |timeout_ms| {
        vec![
            call("light", "on"),
            Action::WaitForTrigger {
                trigger: at("23:45"),
                timeout_ms,
            },
            call("light", "off"),
        ]
    };
    let door = "binary_sensor.front_door";
    home.add(rule("door", vec![becomes_on(door)], vec![], steps(None)))?;
    home.set(door, "on")?;
    assert_eq!(
        home.moments(3 * HOUR).await,
        ["2026-12-24 22:10:00 +03:00", "2026-12-24 23:45:00 +03:00"]
    );
    // One that does not wait as long as that.
    home.remove_first();
    let hour = Some(HOUR * 1000);
    home.add(rule("door", vec![becomes_on(door)], vec![], steps(hour)))?;
    home.set(door, "off")?;
    home.set(door, "on")?;
    assert_eq!(home.moments(DAY).await, ["2026-12-25 01:10:00 +03:00"]);
    Ok(())
}

/// The time of a rule that nobody can read is told when the rule is made. The
/// one before it stays.
#[tokio::test(start_paused = true)]
async fn a_time_that_is_none_is_refused() -> TestResult {
    let start = datetime!(2026-12-24 6:00:00 +3);
    let mut home = hens(start, "Europe/Istanbul", vec![at("07:00")])?;
    for (trigger, reason) in [
        (at("24:00"), "`24:00` is no time of day"),
        (at("7"), "`7` is no time of day"),
        (at("07:00:00:00"), "`07:00:00:00` is no time of day"),
        (at("sunset"), "`sunset` is no time of day"),
        (on(&[], "07:00"), "there is no day of the week for `07:00`"),
        (
            pattern(["24", "-", "-"]),
            "`24` is no pattern for the hours",
        ),
        (
            pattern(["-", "60", "-"]),
            "`60` is no pattern for the minutes",
        ),
        (
            pattern(["-", "-", "/0"]),
            "`/0` is no pattern for the seconds",
        ),
        (
            pattern(["-", "-", "-5"]),
            "`-5` is no pattern for the seconds",
        ),
        (pattern(["-", "", "-"]), "`` is no pattern for the minutes"),
        (
            pattern(["-", "-", "-"]),
            "a pattern needs hours, minutes or seconds",
        ),
    ] {
        let refused = home
            .engine
            .register(rule("hens", vec![trigger], vec![], vec![]));
        let error = refused.err().ok_or(reason)?.to_string();
        assert_eq!(error, format!("config invalid: {reason}"));
    }
    assert_eq!(home.moments(DAY).await, ["2026-12-24 07:00:00 +03:00"]);
    let hens = home.engine.get("hens").ok_or("the rule is there")?;
    assert_eq!(hens.config.actions.len(), 1, "it is the one from before");
    assert_eq!(hens.run_count, 1);
    Ok(())
}

/// The timer is a task of Tokio.
#[test]
fn a_rule_by_the_clock_needs_a_runtime() -> TestResult {
    let start = datetime!(2026-12-24 6:00:00 +3);
    let error = hens(start, "Europe/Istanbul", vec![at("07:00")]).err();
    let error = error.ok_or("there is no runtime")?.to_string();
    assert_eq!(
        error,
        "a rule by the clock can only be made in a Tokio runtime"
    );
    Ok(())
}

/// A test that holds the clock lets an hour pass at once, and the rules that
/// were due in it run.
#[tokio::test(start_paused = true)]
async fn time_that_a_test_lets_pass_starts_rules() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 6:55:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    home.wait(1).await;
    hands.pass(Duration::from_secs(4 * MINUTE));
    assert_eq!(home.moments(0).await, NOTHING);
    hands.pass(Duration::from_secs(HOUR));
    assert_eq!(home.moments(0).await, ["2026-12-24 07:59:01 +03:00"]);
    Ok(())
}

/// The time counts from the moment in which a rule is made, not from the
/// first look of the timer, which may be a little later.
#[tokio::test(start_paused = true)]
async fn time_that_passes_before_the_timer_looks_counts_too() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 6:30:00 +3));
    let mut home = hens_by(&hands, vec![at("07:00")])?;
    hands.pass(Duration::from_secs(45 * MINUTE));
    assert_eq!(home.moments(0).await, ["2026-12-24 07:15:00 +03:00"]);
    Ok(())
}

/// What comes from a timer waits for the bus to say that it is its turn.
#[tokio::test(start_paused = true)]
async fn a_timer_asks_the_bus_for_its_turn() -> TestResult {
    let shop = Arc::new(Shop::default());
    shop.is_shut.store(true, Ordering::SeqCst);
    let hands = TestClock::at(datetime!(2026-12-24 6:30:00 +3));
    let clock = hands.clock().in_zone("Europe/Istanbul")?;
    let mut home = Home::on(shop.clone(), clock, &["test.time", "test.lasts"])?;
    home.add(rule(
        "by the clock",
        vec![pattern(["*", "0", "0"])],
        vec![],
        vec![call("test", "time")],
    ))?;
    let door = Trigger::Lasting {
        trigger: Box::new(becomes_on("binary_sensor.door")),
        milliseconds: 5 * MINUTE * 1000,
    };
    home.add(rule(
        "door",
        vec![door],
        vec![],
        vec![call("test", "lasts")],
    ))?;
    home.set("binary_sensor.door", "on")?;
    assert_eq!(home.moments(HOUR).await, NOTHING);
    shop.is_shut.store(false, Ordering::SeqCst);
    home.set("binary_sensor.door", "off")?;
    home.set("binary_sensor.door", "on")?;
    home.wait(HOUR).await;
    assert_eq!(home.called().await, ["test.lasts", "test.time"]);
    Ok(())
}

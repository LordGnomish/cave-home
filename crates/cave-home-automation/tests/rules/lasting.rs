// SPDX-License-Identifier: Apache-2.0
//! States that last: `for` of a trigger and of a condition.
//!
//! The behaviour is that of `state.py` and `numeric_state.py` in
//! `components/homeassistant/triggers/`, `components/template/trigger.py` and
//! `helpers/condition.py` of release 2026.5.2.

use std::collections::BTreeMap;

use cave_home_automation::automation::conditions::ConditionStateValue;
use cave_home_automation::automation::{Action, Condition, Trigger};
use cave_home_automation::clock::TestClock;
use serde_json::json;
use time::macros::datetime;
use tokio::runtime::Handle;

use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

const MINUTE: u64 = 60;

/// `trigger`, once it has been so for `seconds`.
fn lasting(trigger: Trigger, seconds: u64) -> Trigger {
    Trigger::Lasting {
        trigger: Box::new(trigger),
        milliseconds: seconds * 1000,
    }
}

fn changes(entity_id: &str, from: Option<&str>, to: Option<&str>) -> Trigger {
    Trigger::State {
        entity_id: entity_id.into(),
        from: from.map(Into::into),
        to: to.map(Into::into),
    }
}

fn above(entity_id: &str, limit: f64) -> Trigger {
    Trigger::NumericState {
        entity_id: entity_id.into(),
        above: Some(limit),
        below: None,
    }
}

fn template(value_template: &str) -> Trigger {
    Trigger::Template {
        value_template: value_template.into(),
    }
}

/// A home with one rule, `test.go` when `trigger` fires, in which it is noon.
fn home_with(trigger: Trigger) -> Result<Home, Box<dyn std::error::Error>> {
    let noon = datetime!(2026-12-24 12:00:00 +3);
    let mut home = Home::at(noon, "Europe/Istanbul", &["test.go", "test.end"])?;
    home.add(rule(
        "rule",
        vec![trigger],
        vec![],
        vec![call("test", "go")],
    ))?;
    Ok(home)
}

/// Nobody has passed the sensor in the cellar for ten minutes: the light goes
/// off, at the end of them and once.
#[tokio::test(start_paused = true)]
async fn a_state_that_lasts_starts_a_rule_when_the_time_is_up() -> TestResult {
    let motion = "binary_sensor.cellar";
    let quiet = lasting(changes(motion, None, Some("off")), 10 * MINUTE);
    let mut home = home_with(quiet)?;
    home.set(motion, "on")?;
    home.wait(20 * MINUTE).await;
    home.set(motion, "off")?;
    assert_eq!(home.moments(10 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await, ["2026-12-24 12:30:00 +03:00"]);
    assert_eq!(home.moments(60 * MINUTE).await, NOTHING);
    Ok(())
}

/// Somebody comes back a second before: the time counts from the last one who
/// left. A battery that gets weaker is nobody.
#[tokio::test(start_paused = true)]
async fn a_state_that_does_not_last_starts_nothing() -> TestResult {
    let motion = "binary_sensor.cellar";
    let quiet = lasting(changes(motion, None, Some("off")), 10 * MINUTE);
    let mut home = home_with(quiet)?;
    home.set(motion, "off")?;
    home.wait(10 * MINUTE - 1).await;
    home.set(motion, "on")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    home.set(motion, "off")?;
    home.wait(4 * MINUTE).await;
    home.set_with(motion, "off", &[("battery", json!(12))])?;
    home.set_with(motion, "off", &[("battery", json!(11))])?;
    assert_eq!(home.moments(6 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await.len(), 1);

    // Nor is a sensor that has gone, or that nobody can reach, quiet.
    home.set(motion, "on")?;
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    assert!(home.states.async_remove(motion, None));
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    home.set(motion, "unavailable")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    Ok(())
}

/// The washing machine has left `spinning`. Whatever it says next, the time
/// goes on, until it spins again.
#[tokio::test(start_paused = true)]
async fn a_state_that_was_left_stays_left() -> TestResult {
    let machine = "sensor.washing_machine";
    let done = lasting(changes(machine, Some("spinning"), None), 5 * MINUTE);
    let mut home = home_with(done)?;
    home.set(machine, "spinning")?;
    home.set(machine, "draining")?;
    home.wait(2 * MINUTE).await;
    home.set(machine, "idle")?;
    assert_eq!(
        home.moments(3 * MINUTE).await,
        ["2026-12-24 12:05:00 +03:00"]
    );
    home.set(machine, "spinning")?;
    home.set(machine, "draining")?;
    home.wait(2 * MINUTE).await;
    home.set(machine, "spinning")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    // From one state to another one, and it has to stay in that.
    home.remove_first();
    let drained = changes(machine, Some("spinning"), Some("draining"));
    home.add(rule(
        "rule",
        vec![lasting(drained, 5 * MINUTE)],
        vec![],
        vec![call("test", "go")],
    ))?;
    home.set(machine, "draining")?;
    home.wait(2 * MINUTE).await;
    home.set(machine, "idle")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    home.set(machine, "spinning")?;
    home.set(machine, "draining")?;
    assert_eq!(home.moments(5 * MINUTE).await.len(), 1);
    Ok(())
}

/// Without `from` and `to` everything new counts, an attribute as well. A new
/// state ends the time of the one before. A new attribute does not, because
/// the state is still the same: its own time is one more
/// (`state_automation_listener` has a timer for each change it takes).
#[tokio::test(start_paused = true)]
async fn any_change_that_nothing_follows() -> TestResult {
    let dryer = "sensor.tumble_dryer";
    let mut home = home_with(lasting(changes(dryer, None, None), 5 * MINUTE))?;
    let tasks = || Handle::current().metrics().num_alive_tasks();
    let before = tasks();
    for state in ["warm", "hot", "cool"] {
        home.set(dryer, state)?;
        assert_eq!(home.moments(4 * MINUTE).await, NOTHING, "{state}");
    }
    assert_eq!(home.moments(MINUTE).await.len(), 1);
    home.set(dryer, "warm")?;
    home.wait(2 * MINUTE).await;
    home.set_with(dryer, "warm", &[("door", json!("shut"))])?;
    assert_eq!(tasks(), before + 1, "one timer for both");
    assert_eq!(home.moments(3 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await.len(), 1, "warm for five minutes");
    assert_eq!(home.moments(2 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await.len(), 1, "and with a shut door");
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    Ok(())
}

/// The boiler is too hot, and stays so: how hot it is does not matter. A
/// value that is no number is not beyond the limit, and it does not count as
/// one that has cooled down either.
#[tokio::test(start_paused = true)]
async fn a_number_that_stays_beyond_the_limit() -> TestResult {
    let boiler = "sensor.boiler";
    let mut home = home_with(lasting(above(boiler, 75.0), 3 * MINUTE))?;
    home.set(boiler, "60")?;
    home.set(boiler, "76")?;
    home.wait(MINUTE).await;
    home.set(boiler, "81")?;
    home.wait(MINUTE).await;
    home.set(boiler, "79.5")?;
    assert_eq!(home.moments(MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await, ["2026-12-24 12:03:00 +03:00"]);
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING, "it is still hot");

    home.set(boiler, "70")?;
    home.set(boiler, "76")?;
    home.wait(2 * MINUTE).await;
    home.set(boiler, "75")?;
    assert_eq!(
        home.moments(30 * MINUTE).await,
        NOTHING,
        "it has cooled down"
    );

    home.set(boiler, "76")?;
    home.wait(MINUTE).await;
    home.set(boiler, "defect")?;
    home.wait(MINUTE).await;
    home.set(boiler, "76")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    home.set(boiler, "unavailable")?;
    home.set(boiler, "76")?;
    assert_eq!(home.moments(3 * MINUTE).await.len(), 1);

    home.set(boiler, "70")?;
    home.set(boiler, "76")?;
    assert!(home.states.async_remove(boiler, None));
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING, "it is gone");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_template_that_stays_true() -> TestResult {
    let draught = "{{ is_state('cover.skylight', 'open') and is_state('cover.hatch', 'open') }}";
    let mut home = home_with(lasting(template(draught), 2 * MINUTE))?;
    home.set("cover.skylight", "open")?;
    home.set("cover.hatch", "open")?;
    home.wait(MINUTE).await;
    home.set("sensor.garden_air", "4")?;
    assert_eq!(home.moments(MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await, ["2026-12-24 12:02:00 +03:00"]);
    home.set("cover.hatch", "shut")?;
    home.set("cover.hatch", "open")?;
    home.wait(MINUTE).await;
    home.set("cover.skylight", "shut")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    Ok(())
}

/// A result that is another one ends the time, also if both are a yes: 5
/// and 6 are. The template has to say no first then.
#[tokio::test(start_paused = true)]
async fn a_template_with_another_result_has_not_stayed_the_same() -> TestResult {
    let guests = "sensor.guests";
    let mut home = home_with(lasting(
        template("{{ states('sensor.guests') }}"),
        2 * MINUTE,
    ))?;
    home.set(guests, "0")?;
    home.set(guests, "5")?;
    home.wait(MINUTE).await;
    home.set_with(guests, "5", &[("late", json!(1))])?;
    assert_eq!(home.moments(MINUTE).await, ["2026-12-24 12:02:00 +03:00"]);
    home.set(guests, "0")?;
    home.set(guests, "5")?;
    home.wait(MINUTE).await;
    home.set(guests, "6")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    home.set(guests, "0")?;
    home.set(guests, "6")?;
    assert_eq!(home.moments(2 * MINUTE).await.len(), 1);
    Ok(())
}

/// A template that cannot be answered for a moment says neither yes nor no.
#[tokio::test(start_paused = true)]
async fn a_template_with_an_error_leaves_the_time_alone() -> TestResult {
    let wind = "sensor.wind";
    let storm = "{{ states('sensor.wind') | int > 60 }}";
    let mut home = home_with(lasting(template(storm), 2 * MINUTE))?;
    home.set(wind, "10")?;
    home.set(wind, "70")?;
    home.wait(MINUTE).await;
    home.set(wind, "unavailable")?;
    assert_eq!(home.moments(MINUTE).await, ["2026-12-24 12:02:00 +03:00"]);
    // The answer after the error is a new one.
    home.set(wind, "10")?;
    home.set(wind, "70")?;
    home.set(wind, "unavailable")?;
    home.wait(MINUTE).await;
    home.set(wind, "71")?;
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    Ok(())
}

/// A rule that is turned off or taken away waits for nothing, and what has
/// changed in the meantime is no news when it is turned on again.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_turned_off_stops_waiting() -> TestResult {
    let motion = "binary_sensor.cellar";
    let quiet = lasting(changes(motion, None, Some("off")), 10 * MINUTE);
    let mut home = home_with(quiet)?;
    let tasks = || Handle::current().metrics().num_alive_tasks();
    let before = tasks();
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    assert_eq!(tasks(), before + 1, "one timer for a trigger that waits");
    assert!(home.engine.disable("rule"));
    home.wait(MINUTE).await;
    assert_eq!(tasks(), before);
    assert!(home.engine.enable("rule"));
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);

    assert!(home.engine.disable("rule"));
    home.set(motion, "on")?;
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    assert!(home.engine.enable("rule"));
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);

    home.set(motion, "on")?;
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    home.remove_first();
    assert_eq!(home.moments(30 * MINUTE).await, NOTHING);
    assert_eq!(tasks(), before);
    Ok(())
}

/// The time is up while the rule still does what it did the last time.
#[tokio::test(start_paused = true)]
async fn a_time_that_is_up_while_the_rule_runs_does_not_start_it_again() -> TestResult {
    let noon = datetime!(2026-12-24 12:00:00 +3);
    let mut home = Home::at(noon, "Europe/Istanbul", &["test.go", "test.end"])?;
    let steps = vec![
        call("test", "go"),
        Action::Delay {
            milliseconds: 20 * MINUTE * 1000,
        },
        call("test", "end"),
    ];
    let door = "binary_sensor.fridge";
    let open = lasting(becomes_on(door), 2 * MINUTE);
    home.add(rule("fridge", vec![open], vec![], steps))?;
    home.set(door, "on")?;
    assert_eq!(
        home.moments(3 * MINUTE).await,
        ["2026-12-24 12:02:00 +03:00"]
    );
    home.set(door, "off")?;
    home.set(door, "on")?;
    assert_eq!(
        home.moments(60 * MINUTE).await,
        ["2026-12-24 12:22:00 +03:00"],
        "it ends once and does not begin again"
    );
    Ok(())
}

/// What a condition asks is asked when the time is up.
#[tokio::test(start_paused = true)]
async fn conditions_count_at_the_end_of_the_time() -> TestResult {
    let noon = datetime!(2026-12-24 12:00:00 +3);
    let mut home = Home::at(noon, "Europe/Istanbul", &["test.go"])?;
    let motion = "binary_sensor.cellar";
    let quiet = lasting(changes(motion, None, Some("off")), 10 * MINUTE);
    let light_is_on = Condition::State {
        entity_id: "light.cellar".into(),
        state: ConditionStateValue::Single("on".into()),
    };
    home.add(rule(
        "cellar",
        vec![quiet],
        vec![light_is_on],
        vec![call("test", "go")],
    ))?;
    home.set("light.cellar", "off")?;
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    home.set("light.cellar", "on")?;
    assert_eq!(home.moments(9 * MINUTE).await.len(), 1);
    home.set(motion, "on")?;
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    home.set("light.cellar", "off")?;
    assert_eq!(home.moments(9 * MINUTE).await, NOTHING);
    Ok(())
}

/// No time at all is a trigger like any other.
#[tokio::test(start_paused = true)]
async fn no_time_is_no_wait() -> TestResult {
    let mut home = home_with(lasting(becomes_on("switch.kettle"), 0))?;
    let tasks = || Handle::current().metrics().num_alive_tasks();
    let before = tasks();
    home.set("switch.kettle", "on")?;
    assert_eq!(tasks(), before + 1, "the rule itself");
    assert_eq!(home.called().await, ["test.go"]);
    Ok(())
}

/// Ten minutes are ten minutes, also when somebody sets the clock.
#[tokio::test(start_paused = true)]
async fn a_time_goes_on_when_the_clock_is_set() -> TestResult {
    let hands = TestClock::at(datetime!(2026-12-24 12:00:00 +3));
    let mut home = Home::by(hands.clock(), &["test.go"])?;
    let motion = "binary_sensor.cellar";
    let quiet = lasting(changes(motion, None, Some("off")), 10 * MINUTE);
    home.add(rule(
        "cellar",
        vec![quiet],
        vec![],
        vec![call("test", "go")],
    ))?;
    home.set(motion, "off")?;
    home.wait(MINUTE).await;
    hands.set(datetime!(2026-12-24 15:00:00 +3));
    assert_eq!(home.moments(9 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await.len(), 1);
    home.set(motion, "on")?;
    home.set(motion, "off")?;
    hands.set(datetime!(2026-12-24 9:00:00 +3));
    assert_eq!(home.moments(10 * MINUTE).await.len(), 1);
    Ok(())
}

/// A step waits until the visitor has been at the door for a while.
#[tokio::test(start_paused = true)]
async fn a_step_waits_for_a_state_that_lasts() -> TestResult {
    let noon = datetime!(2026-12-24 12:00:00 +3);
    let mut home = Home::at(noon, "Europe/Istanbul", &["test.go", "test.end"])?;
    let steps = vec![
        call("test", "go"),
        Action::WaitForTrigger {
            trigger: lasting(becomes_on("binary_sensor.doormat"), 30),
            timeout_ms: Some(5 * MINUTE * 1000),
        },
        call("test", "end"),
    ];
    home.add(rule("bell", vec![becomes_on("switch.bell")], vec![], steps))?;
    home.set("switch.bell", "on")?;
    home.wait(10).await;
    home.set("binary_sensor.doormat", "on")?;
    home.wait(20).await;
    home.set("binary_sensor.doormat", "off")?;
    home.set("binary_sensor.doormat", "on")?;
    assert_eq!(home.called().await, ["test.go"]);
    assert_eq!(home.moments(30).await.len(), 1);
    assert_eq!(home.moments(10 * MINUTE).await, NOTHING);
    Ok(())
}

/// Something that happens in a moment cannot last.
#[tokio::test(start_paused = true)]
async fn an_event_and_a_time_cannot_last() -> TestResult {
    let home = home_with(becomes_on("light.a"))?;
    let ring = Trigger::Event {
        event_type: "doorbell".into(),
        event_data: None,
    };
    let at_seven = Trigger::Time { at: "07:00".into() };
    let twice = lasting(becomes_on("light.a"), 5);
    for trigger in [ring, at_seven, twice] {
        let triggers = vec![lasting(trigger, 5)];
        let refused = home.engine.register(rule("rule", triggers, vec![], vec![]));
        let error = refused.err().ok_or("it was taken")?.to_string();
        assert_eq!(
            error,
            "config invalid: only a state, a number or a template can last"
        );
    }
    Ok(())
}

/// The condition: the heating has been off for longer than an hour. Exactly
/// an hour is not longer (`duration > entity.last_changed`).
#[tokio::test(start_paused = true)]
async fn a_condition_asks_how_long_a_state_has_lasted() -> TestResult {
    let home = home_with(becomes_on("light.a"))?;
    let off = |states: &[&str]| Condition::Lasting {
        entity_id: "climate.attic".into(),
        state: match states {
            [only] => ConditionStateValue::Single((*only).into()),
            _ => ConditionStateValue::Many(states.iter().map(|s| (*s).into()).collect()),
        },
        milliseconds: 60 * MINUTE * 1000,
    };
    let cold = off(&["off"]);
    assert!(
        cold.evaluate(&home.states).is_err(),
        "there is no such entity"
    );
    home.set("climate.attic", "off")?;
    home.wait(60 * MINUTE - 1).await;
    assert!(!cold.evaluate(&home.states)?);
    // Another attribute is not another state.
    home.set_with("climate.attic", "off", &[("temperature", json!(9))])?;
    home.wait(1).await;
    assert!(!cold.evaluate(&home.states)?, "not longer than an hour");
    home.wait(1).await;
    assert!(cold.evaluate(&home.states)?);
    assert!(!off(&["heat"]).evaluate(&home.states)?);

    // One of several states, but the one it is in counts, not all together.
    let resting = off(&["off", "idle"]);
    assert!(resting.evaluate(&home.states)?);
    home.set("climate.attic", "idle")?;
    assert!(!resting.evaluate(&home.states)?);
    home.wait(60 * MINUTE + 1).await;
    assert!(resting.evaluate(&home.states)?);
    Ok(())
}

/// The form of the engine, for whoever keeps rules in it.
#[test]
fn the_form_of_the_engine() -> TestResult {
    let motion = "binary_sensor.cellar";
    let quiet = lasting(changes(motion, None, Some("off")), 90);
    let written = json!({"platform": "lasting", "milliseconds": 90_000, "trigger":
        {"platform": "state", "entity_id": motion, "from": null, "to": "off"}});
    assert_eq!(serde_json::to_value(&quiet)?, written);
    let read: Trigger = serde_json::from_value(written.clone())?;
    assert_eq!(serde_json::to_value(&read)?, written);
    let cold = Condition::Lasting {
        entity_id: "climate.attic".into(),
        state: ConditionStateValue::Single("off".into()),
        milliseconds: 5_000,
    };
    assert_eq!(
        serde_json::to_value(&cold)?,
        json!({"condition": "lasting", "entity_id": "climate.attic", "state": "off",
               "milliseconds": 5_000})
    );
    Ok(())
}

/// The run belongs to the event with which the time began.
#[tokio::test(start_paused = true)]
async fn a_run_has_the_context_of_the_change_it_waited_after() -> TestResult {
    let home = home_with(lasting(becomes_on("light.a"), MINUTE))?;
    let context = cave_home_automation::Context::new();
    let id = context.id.clone();
    home.states
        .async_set("light.a", "on", BTreeMap::new(), false, Some(context))?;
    let (_listening, mut calls) = home.contexts();
    home.set_with("light.a", "on", &[("brightness", json!(4))])?;
    home.wait(MINUTE).await;
    assert_eq!(calls.recv().await, Some(id));
    Ok(())
}

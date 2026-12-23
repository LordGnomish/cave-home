// SPDX-License-Identifier: Apache-2.0
//! What the home hears when a rule begins: the event `automation_triggered`
//! (described at <https://www.home-assistant.io/docs/configuration/events/>),
//! which other rules can follow. It is sent when the rule counts as running
//! and before its first step (`started_action` in
//! `components/automation/__init__.py` of release 2026.5.2).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use cave_home_automation::automation::conditions::ConditionStateValue;
use cave_home_automation::automation::{Action, AutomationConfig, Condition, Trigger};
use cave_home_automation::{Context, Event, ListenerHandle};
use serde_json::{Value, json};

use crate::forms::read;
use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

const BUTTON: &str = "binary_sensor.button";

/// The start of the rule `name`, or of any with `None`.
fn start_of(name: Option<&str>) -> Trigger {
    Trigger::Event {
        event_type: "automation_triggered".into(),
        event_data: name.map(|name| json!({ "name": name })),
    }
}

/// The rule for the bell, with its name.
fn bell(steps: Vec<Action>) -> AutomationConfig {
    AutomationConfig {
        alias: Some("The bell at the gate".into()),
        ..rule("bell", vec![becomes_on(BUTTON)], vec![], steps)
    }
}

/// Everything the bus tells from now on.
fn heard(home: &Home) -> (ListenerHandle, Arc<Mutex<Vec<Event>>>) {
    let events = Arc::<Mutex<Vec<Event>>>::default();
    let list = events.clone();
    let listening = home.listen("*", move |event| {
        let mut events = list.lock().unwrap_or_else(PoisonError::into_inner);
        events.push(event.clone());
    });
    (listening, events)
}

/// What has been told since the last time.
fn told(events: &Mutex<Vec<Event>>) -> Vec<Event> {
    std::mem::take(&mut *events.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The data of the starts among them.
fn starts(events: &Mutex<Vec<Event>>) -> Vec<Value> {
    let starts = |event: &Event| event.event_type == "automation_triggered";
    let events = told(events).into_iter().filter(starts);
    events.map(|event| event.data).collect()
}

fn press(home: &Home) -> TestResult {
    home.set(BUTTON, "off")?;
    home.set(BUTTON, "on")
}

#[tokio::test]
async fn a_rule_says_that_it_begins() -> TestResult {
    let mut home = Home::with(&["chime.ring"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    let (_listening, events) = heard(&home);
    home.set(BUTTON, "on")?;
    assert_eq!(home.called().await, ["chime.ring"]);
    let mut events = told(&events);
    let changed = events
        .iter()
        .position(|event| event.event_type == "state_changed");
    let changed = events.remove(changed.ok_or("the button is pressed")?);
    let kinds: Vec<&str> = events
        .iter()
        .map(|event| event.event_type.as_str())
        .collect();
    assert_eq!(kinds, ["automation_triggered", "call_service"]);
    assert_eq!(events[0].data, json!({ "name": "The bell at the gate" }));
    // One context for the whole run, which says what it follows.
    let [begins, called] = events.as_slice() else {
        return Err("there are two events".into());
    };
    assert_eq!(begins.context.id, called.context.id);
    assert_ne!(begins.context.id, changed.context.id);
    for event in [begins, called] {
        assert_eq!(event.context.parent_id, Some(changed.context.id.clone()));
    }
    Ok(())
}

/// Not when its conditions are not met, when it is still at work or when it is
/// turned off. But when somebody starts it by hand.
#[tokio::test(start_paused = true)]
async fn a_rule_that_does_not_begin_says_nothing() -> TestResult {
    let mut home = Home::with(&["chime.ring"])?;
    let steps = vec![Action::Delay {
        milliseconds: 60_000,
    }];
    let day = Condition::State {
        entity_id: "sun.sun".into(),
        state: ConditionStateValue::Single("above_horizon".into()),
    };
    home.add(AutomationConfig {
        conditions: vec![day],
        ..bell(steps)
    })?;
    home.set("sun.sun", "below_horizon")?;
    let (_listening, events) = heard(&home);
    press(&home)?;
    assert_eq!(starts(&events), NOTHING, "it is night");
    home.set("sun.sun", "above_horizon")?;
    press(&home)?;
    press(&home)?;
    assert_eq!(starts(&events).len(), 1, "it is still at work");
    home.wait(61).await;
    assert!(home.engine.disable("bell"));
    press(&home)?;
    assert_eq!(starts(&events), NOTHING, "it is turned off");
    assert!(home.engine.run_manual("bell", None, true).await?);
    assert_eq!(starts(&events), [json!({ "name": "The bell at the gate" })]);
    Ok(())
}

/// The light in the garden follows the rule for the bell.
#[tokio::test]
async fn a_rule_can_follow_another() -> TestResult {
    let mut home = Home::with(&["chime.ring", "light.on", "light.dim"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    let bell_rings = vec![start_of(Some("The bell at the gate"))];
    home.add(rule(
        "garden",
        bell_rings,
        vec![],
        vec![call("light", "on")],
    ))?;
    let another = vec![start_of(Some("Another"))];
    home.add(rule("other", another, vec![], vec![call("light", "dim")]))?;
    press(&home)?;
    let mut called = home.called().await;
    called.sort();
    assert_eq!(called, ["chime.ring", "light.on"]);
    Ok(())
}

/// Two rules that follow every other one, and so each other and themselves.
/// Each begins once: whoever is told of a start finds all of them at work
/// whose starts have led to it.
#[tokio::test]
async fn rules_that_follow_each_other_come_to_an_end() -> TestResult {
    let mut home = Home::with(&["chime.ring", "log.one", "log.two"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    for name in ["one", "two"] {
        let every = vec![start_of(None)];
        home.add(rule(name, every, vec![], vec![call("log", name)]))?;
    }
    for _ in 0..3 {
        press(&home)?;
        let mut called = home.called().await;
        called.sort();
        assert_eq!(called, ["chime.ring", "log.one", "log.two"]);
        assert_eq!(home.called().await, NOTHING);
    }
    Ok(())
}

/// A thousand rules in a row, each of which follows the one before, are more
/// than anybody has. None is lost, and they do not use up the stack of the
/// thread on which somebody has pressed the button.
#[tokio::test]
async fn a_long_row_of_rules() -> TestResult {
    let mut home = Home::with(&["chime.ring", "log.line"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    let mut before = "The bell at the gate".to_owned();
    for number in 0..1000 {
        let name = number.to_string();
        let follows = vec![start_of(Some(&before))];
        let line = vec![call("log", "line")];
        home.add(rule(&name, follows, vec![], line))?;
        before = name;
    }
    press(&home)?;
    assert_eq!(home.called().await.len(), 1001);
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}

/// Somebody who hears that a rule begins turns it off, and it does not take
/// its first step. It is free for the next time.
#[tokio::test]
async fn a_rule_that_is_turned_off_when_it_begins() -> TestResult {
    let mut home = Home::with(&["chime.ring"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    let engine = home.engine.clone();
    let listening = home.listen("automation_triggered", move |_| {
        assert!(engine.disable("bell"));
    });
    press(&home)?;
    assert_eq!(home.called().await, NOTHING);
    let ended = home.engine.run_manual("bell", None, true).await.err();
    let error = ended.ok_or("it was turned off")?.to_string();
    assert_eq!(error, "the automation was ended before its last step: bell");
    drop(listening);
    assert!(home.engine.enable("bell"));
    press(&home)?;
    assert_eq!(home.called().await, ["chime.ring"]);
    Ok(())
}

/// The first step waits for the next rule that begins, and that is not the
/// one it stands in.
#[tokio::test]
async fn a_rule_does_not_wait_for_its_own_start() -> TestResult {
    let mut home = Home::with(&["chime.ring", "light.on"])?;
    let wait = Action::WaitForTrigger {
        trigger: start_of(None),
        timeout_ms: None,
    };
    home.add(bell(vec![wait, call("chime", "ring")]))?;
    let garden = vec![becomes_on("switch.garden")];
    home.add(rule("garden", garden, vec![], vec![call("light", "on")]))?;
    press(&home)?;
    assert_eq!(home.called().await, NOTHING);
    home.set("switch.garden", "on")?;
    let mut called = home.called().await;
    called.sort();
    assert_eq!(called, ["chime.ring", "light.on"]);
    Ok(())
}

/// Somebody who is told of a start panics. The rule does not take its first
/// step then, and neither it nor any other is stuck afterwards.
#[tokio::test]
async fn a_listener_that_panics_stops_no_later_start() -> TestResult {
    let mut home = Home::with(&["chime.ring", "light.on"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    let garden = vec![becomes_on("switch.garden")];
    home.add(rule("garden", garden, vec![], vec![call("light", "on")]))?;
    let listening = home.listen("automation_triggered", |event| {
        assert!(event.data.is_null(), "on purpose");
    });
    let pressed = catch_unwind(AssertUnwindSafe(|| press(&home).is_ok()));
    assert!(pressed.is_err());
    drop(listening);
    assert_eq!(home.called().await, NOTHING);
    home.set("switch.garden", "on")?;
    assert_eq!(home.called().await, ["light.on"]);
    press(&home)?;
    assert_eq!(home.called().await, ["chime.ring"]);
    Ok(())
}

/// A rule can ask who is behind an event: a person, or another rule.
#[tokio::test]
async fn a_rule_asks_who_is_behind_an_event() -> TestResult {
    let mut home = Home::with(&["test.one", "test.some"])?;
    let text = r"
- id: one
  triggers: { trigger: event, event_type: go, context: { user_id: ayla } }
  actions: [{ action: test.one }]
- id: some
  triggers: { trigger: event, event_type: go, context: { user_id: [ayla, jon], parent_id: rule } }
  actions: [{ action: test.some }]
";
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    let by = |user_id: &str, parent_id: &str| {
        let some = |id: &str| (!id.is_empty()).then(|| id.to_owned());
        Context::with_links(some(user_id), some(parent_id))
    };
    for (context, expected) in [
        (by("ayla", ""), vec!["test.one"]),
        (by("ayla", "rule"), vec!["test.one", "test.some"]),
        (by("jon", "rule"), vec!["test.some"]),
        (by("jon", "other"), vec![]),
        (by("", ""), vec![]),
    ] {
        home.send_as("go", context);
        let mut called = home.called().await;
        called.sort();
        assert_eq!(called, expected);
    }
    Ok(())
}

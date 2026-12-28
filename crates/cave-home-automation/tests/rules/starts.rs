// SPDX-License-Identifier: Apache-2.0
//! What the home hears when a rule begins: the event `automation_triggered`
//! (described at <https://www.home-assistant.io/docs/configuration/events/>),
//! which other rules can follow. It is sent when the rule counts as running
//! and before its first step (`started_action` in
//! `components/automation/entity.py`).

use std::sync::{Arc, Mutex, PoisonError};

use cave_home_automation::automation::conditions::ConditionStateValue;
use cave_home_automation::automation::{Action, AutomationConfig, Condition, Trigger};
use cave_home_automation::service::service_handler;
use cave_home_automation::{Clock, Context, Event, ListenerHandle, SupportsResponse};
use serde_json::{Value, json};
use time::macros::datetime;

use crate::forms::read;
use crate::support::{Before, Home, NOTHING, TestResult, becomes_on, call, rule};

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
    let said = json!({
        "name": "The bell at the gate", "item_id": "bell",
        "source": "state of binary_sensor.button",
    });
    assert_eq!(events[0].data, said);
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
    let said = json!({ "name": "The bell at the gate", "item_id": "bell" });
    assert_eq!(starts(&events), [said]);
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
/// step then, neither it nor any other is stuck afterwards, and whoever has
/// reported the change hears nothing of it.
#[tokio::test]
async fn a_listener_that_panics_stops_no_later_start() -> TestResult {
    let mut home = Home::with(&["chime.ring", "light.on"])?;
    home.add(bell(vec![call("chime", "ring")]))?;
    let garden = vec![becomes_on("switch.garden")];
    home.add(rule("garden", garden, vec![], vec![call("light", "on")]))?;
    let listening = home.listen("automation_triggered", |event| {
        assert!(event.data.is_null(), "on purpose");
    });
    press(&home)?;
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

/// Something goes wrong in one rule by the clock. The others begin at the same
/// time all the same, and it does itself the next day.
#[tokio::test(start_paused = true)]
async fn a_rule_by_the_clock_does_not_hold_up_the_others() -> TestResult {
    let start = datetime!(2026-01-14 06:59 UTC);
    let mut home = Home::at(start, "UTC", &["test.first", "test.second"])?;
    let text = r#"
- alias: First
  triggers: { trigger: time, at: "07:00" }
  actions: [{ action: test.first }]
- alias: Second
  triggers: { trigger: time, at: "07:00" }
  actions: [{ action: test.second }]
"#;
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    let listening = home.listen("automation_triggered", |event| {
        assert_ne!(event.data["name"], "First", "on purpose");
    });
    home.wait(120).await;
    assert_eq!(home.called().await, ["test.second"]);
    drop(listening);
    home.wait(86_400).await;
    let mut called = home.called().await;
    called.sort();
    assert_eq!(called, ["test.first", "test.second"]);
    Ok(())
}

/// A home with entities for the rules of `text`, and a lamp that is off.
fn home_with(text: &str) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::with(&["test.one", "test.two"])?.with_entities();
    home.set("light.desk", "off")?;
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    Ok(home)
}

/// A rule for every change at home runs once for each: that it runs itself is
/// written into its entity, and is no such change.
#[tokio::test(start_paused = true)]
async fn a_rule_for_every_change_runs_once_for_each() -> TestResult {
    for steps in [
        "[{ action: test.one }]",
        "[{ action: test.one }, { delay: 1 }]",
        "[{ condition: \"{{ false }}\" }]",
    ] {
        let text = format!(
            "- alias: Every\n  mode: parallel\n  triggers: {{ trigger: event, event_type: \
             state_changed }}\n  actions: {steps}\n- alias: Other\n  mode: parallel\n  triggers: \
             {{ trigger: event, event_type: state_changed }}\n  actions: {steps}\n"
        );
        let home = home_with(&text)?;
        home.wait(5).await;
        let runs = || -> Vec<u64> {
            let rules = home.engine.list().into_iter();
            rules.map(|rule| rule.run_count).collect()
        };
        let before = runs();
        home.set("light.desk", "on")?;
        home.wait(5).await;
        let after = runs();
        let new: Vec<u64> = after.iter().zip(&before).map(|(a, b)| a - b).collect();
        assert_eq!(new, [1, 1], "{steps}");
    }
    Ok(())
}

/// Rules that come and go are no change at home either: there would be one for
/// every rule in the file at each start.
#[tokio::test(start_paused = true)]
async fn rules_that_come_and_go_are_no_change_at_home() -> TestResult {
    let every = "- alias: Every\n  mode: parallel\n  triggers: { trigger: event, event_type: \
                 state_changed }\n  actions: [{ action: test.one }]\n";
    let more = |n: u8| {
        format!(
            "- alias: More {n}\n  triggers: {{ trigger: event, event_type: go }}\n  actions: [{{ \
             delay: 1 }}]\n"
        )
    };
    let mut home = home_with(&(every.to_owned() + &more(1) + &more(2) + &more(3)))?;
    home.wait(1).await;
    assert_eq!(home.called().await, NOTHING);
    for _ in 0..3 {
        // The one for every change is the first, and stays.
        home.remove_last();
    }
    home.wait(1).await;
    assert_eq!(home.states.all(Some("automation")).len(), 1);
    assert_eq!(home.called().await, NOTHING);
    // A lamp that comes is a change.
    home.set("light.new", "off")?;
    home.wait(1).await;
    assert_eq!(home.called().await, ["test.one"]);
    Ok(())
}

/// Turning a rule on and off is a change like that of a lamp. Whoever asks for
/// the entity of a rule by its name hears of its runs as well.
#[tokio::test(start_paused = true)]
async fn a_rule_can_ask_for_the_changes_of_another() -> TestResult {
    let text = r"
- alias: Desk
  triggers: { trigger: event, event_type: go }
  actions: [{ delay: 1 }]
- alias: Every
  mode: queued
  triggers: { trigger: event, event_type: state_changed }
  actions: [{ action: test.one }]
- alias: Named
  mode: queued
  triggers:
    trigger: event
    event_type: state_changed
    event_data: { entity_id: automation.desk }
  actions: [{ action: test.two }]
";
    let mut home = home_with(text)?;
    home.wait(5).await;
    home.called().await;
    home.send("go", json!({}));
    home.wait(5).await;
    assert_eq!(home.called().await, ["test.two", "test.two"]);
    let ids: Vec<String> = home
        .engine
        .list()
        .into_iter()
        .map(|a| a.config.id)
        .collect();
    let desk = ids.iter().find(|id| id.starts_with("Desk"));
    assert!(home.engine.disable(desk.ok_or("the rule is there")?));
    home.wait(5).await;
    let mut called = home.called().await;
    called.sort();
    assert_eq!(called, ["test.one", "test.two"]);
    Ok(())
}

/// Two rules, each for the entity of the other: a run is told to the other
/// when it begins and when it ends, and what follows from a rule does not
/// start it again.
#[tokio::test(start_paused = true)]
async fn two_rules_that_look_at_each_other_come_to_an_end() -> TestResult {
    for (more, steps) in [
        ("", "{ condition: \"{{ true }}\" }"),
        ("", "{ condition: \"{{ false }}\" }"),
        ("", "{ delay: 1 }"),
        (", for: 2", "{ condition: \"{{ false }}\" }"),
    ] {
        let text = format!(
            "- alias: One\n  mode: parallel\n  triggers:\n    - {{ trigger: state, entity_id: \
             automation.two{more} }}\n    - {{ trigger: event, event_type: go }}\n  actions: \
             [{{ action: test.one }}, {steps}]\n- alias: Two\n  mode: parallel\n  triggers: {{ \
             trigger: state, entity_id: automation.one{more} }}\n  actions: [{{ action: test.two \
             }}, {steps}]\n"
        );
        let mut home = home_with(&text)?;
        home.wait(20).await;
        home.called().await;
        home.send("go", json!({}));
        home.wait(20).await;
        let called = home.called().await;
        let count = |name: &str| called.iter().filter(|called| *called == name).count();
        assert_eq!(count("test.one"), 1, "{steps}: {called:?}");
        assert!((1..=2).contains(&count("test.two")), "{steps}: {called:?}");
        home.wait(20).await;
        assert_eq!(home.called().await, NOTHING);
    }
    Ok(())
}

/// Each rule begins when the one before has ended. However long the row is,
/// it is gone through to its end.
#[tokio::test(start_paused = true)]
async fn a_long_row_of_rules_one_behind_the_other() -> TestResult {
    const ROW: usize = 400;
    let rule = |number: usize| {
        let before = number.saturating_sub(1);
        format!(
            "- alias: Row {number}\n  triggers:\n    - {{ trigger: state, entity_id: \
             automation.row_{before} }}\n  conditions: \"{{{{ trigger.to_state.attributes.current \
             == 0 and trigger.from_state.attributes.current == 1 }}}}\"\n  actions: [{{ condition: \
             \"{{{{ true }}}}\" }}]\n"
        )
    };
    let first = "- alias: Row 0\n  triggers: { trigger: event, event_type: go }\n  actions: [{ \
                 condition: \"{{ true }}\" }]\n";
    let rules: String = (1..ROW).map(rule).collect();
    let home = home_with(&(first.to_owned() + &rules))?;
    home.send("go", json!({}));
    home.wait(5).await;
    let rules = home.engine.list();
    assert_eq!(rules.len(), ROW);
    assert!(rules.iter().all(|rule| rule.run_count == 1));
    Ok(())
}

/// Whoever has the turn turns the rule off at the moment in which a run ends.
/// The entity says that the rule is off, and not what it was before.
#[tokio::test(start_paused = true)]
async fn an_entity_says_how_its_rule_is_at_that_moment() -> TestResult {
    let bus = Arc::new(Before::default());
    let mut home = Home::on(bus.clone(), Clock::system(), &[])?.with_entities();
    let text = "- alias: Desk\n  triggers: { trigger: event, event_type: go }\n  actions: [{ \
                delay: 1 }]\n";
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    let id = home.engine.list()[0].config.id.clone();
    home.send("go", json!({}));
    let engine = home.engine.clone();
    // The next turn is that of the end of the run.
    bus.once(move || assert!(engine.disable(&id)));
    home.wait(5).await;
    let desk = home.states.get("automation.desk").ok_or("it is there")?;
    assert_eq!(desk.state, "off");
    assert!(!home.engine.list()[0].enabled);
    Ok(())
}

/// Something goes wrong in a step, at the start of a run or later. That run has
/// failed, the rule does not count as running, and those behind it begin.
#[tokio::test(start_paused = true)]
async fn a_step_that_goes_wrong_ends_its_run() -> TestResult {
    for pause in ["", "    - delay: 1\n"] {
        let mut home = Home::with(&["test.go"])?.with_entities();
        let torn = service_handler(|call| {
            assert!(call.data.is_null(), "on purpose");
            async { Ok(None) }
        });
        home.services
            .register("test", "torn", torn, None, SupportsResponse::None);
        let text = format!(
            "- id: first\n  alias: first\n  triggers: {{ trigger: event, event_type: go }}\n  \
             actions:\n{pause}    - action: test.torn\n    - action: test.go\n- id: second\n  alias: \
             second\n  triggers: {{ trigger: event, event_type: automation_triggered, event_data: \
             {{ name: first }} }}\n  actions: [{{ action: test.go }}]\n"
        );
        for rule in read(&text)?.rules {
            home.add(rule.config)?;
        }
        for round in 1..=2 {
            home.send("go", Value::Null);
            home.wait(3).await;
            assert_eq!(home.called().await, ["test.go"], "{round}");
            let first = home.engine.list().into_iter();
            let mut first = first.filter(|rule| rule.config.id == "first");
            let first = first.next().ok_or("no rule")?;
            assert_eq!((first.run_count, first.error_count), (0, round));
            let shown = home.states.get("automation.first").ok_or("no entity")?;
            assert_eq!(shown.attributes["current"], 0);
        }
    }
    Ok(())
}

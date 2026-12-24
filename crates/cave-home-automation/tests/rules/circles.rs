// SPDX-License-Identifier: Apache-2.0
//! Rules that start each other by way of the devices they switch.

use std::collections::BTreeMap;
use std::time::Duration;

use cave_home_automation::automation::Action;
use cave_home_automation::script::Script;
use cave_home_automation::service::{ServiceCall, service_handler};
use cave_home_automation::{StateMachine, SupportsResponse};

use serde_json::{Value, json};

use crate::forms::read;
use crate::places::Kitchen;
use crate::support::{Home, NOTHING, TestResult};

/// A home with two lamps that do what they are asked for and say so 30 ms
/// later, one on and the other off, and with the rules of `text`.
fn lamps(text: &str) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = with_lamps()?;
    home.set("light.one", "on")?;
    home.set("light.two", "off")?;
    add(&mut home, text)?;
    Ok(home)
}

/// A home in which every lamp does what it is asked for and says so 30 ms
/// later. One that is asked for `steps` says so many times how bright it is.
fn with_lamps() -> Result<Home, Box<dyn std::error::Error>> {
    with_lamps_after(30)
}

/// The same home with lamps that take `answer` milliseconds.
fn with_lamps_after(answer: u64) -> Result<Home, Box<dyn std::error::Error>> {
    let home = Home::with(&["test.go", "test.other"])?;
    for state in ["on", "off"] {
        let states = home.states.clone();
        let handler = service_handler(move |call| {
            let states = states.clone();
            async move {
                tokio::spawn(async move {
                    let steps = call.data["steps"].as_u64();
                    let given = call.data["brightness"].as_u64();
                    let warm = call.data.get("color_temp");
                    let lamps = asked(&states, &call);
                    for step in 0..steps.unwrap_or(1) {
                        tokio::time::sleep(Duration::from_millis(answer)).await;
                        for lamp in &lamps {
                            let mut said = attributes(&states, lamp);
                            if given.or(steps).is_some() {
                                let bright = json!(given.unwrap_or(0) + step);
                                said.insert("brightness".to_owned(), bright);
                            }
                            if let Some(warm) = warm {
                                said.insert("color_temp".to_owned(), warm.clone());
                            }
                            let _ = states.async_set(lamp, state, said, false, None);
                        }
                    }
                });
                Ok(None)
            }
        });
        let service = format!("turn_{state}");
        home.services
            .register("light", &service, handler, None, SupportsResponse::None);
    }
    Ok(home)
}

/// Whom a call is for: those that it names, or all of its kind.
fn asked(states: &StateMachine, call: &ServiceCall) -> Vec<String> {
    let ids = &call.data["entity_id"];
    if ids == "all" {
        return states.entity_ids(Some(&call.domain));
    }
    let ids = ids.as_array().into_iter().flatten();
    ids.filter_map(Value::as_str).map(str::to_owned).collect()
}

fn add(home: &mut Home, text: &str) -> TestResult {
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    Ok(())
}

fn attributes(states: &StateMachine, id: &str) -> BTreeMap<String, Value> {
    let state = states.get(id);
    state.map(|state| state.attributes).unwrap_or_default()
}

fn brightness(home: &Home, lamp: &str) -> Option<u64> {
    home.states
        .get(lamp)?
        .attributes
        .get("brightness")?
        .as_u64()
}

/// Somebody moves a slider or turns a ring: `name` of `id` is `value` now.
fn moves(home: &Home, id: &str, name: &str, value: Value) -> TestResult {
    let mut said = attributes(&home.states, id);
    said.insert(name.to_owned(), value);
    home.states.async_set(id, "on", said, false, None)?;
    Ok(())
}

/// `light.l1` to `light.l<number>`, all of them in `state`.
fn row_of(home: &Home, number: usize, state: &str) -> Result<String, Box<dyn std::error::Error>> {
    let names: Vec<String> = (1..=number).map(|n| format!("light.l{n}")).collect();
    for name in &names {
        home.set(name, state)?;
    }
    Ok(names.join(", "))
}

/// `light.<follower>` does what `light.<leader>` does, if `condition` is met.
fn follows(follower: &str, leader: &str, condition: &str) -> String {
    let rule = |state: &str| {
        format!(
            "- id: {follower} {state}\n  mode: queued\n  triggers: {{ trigger: state, entity_id: \
             light.{leader}, to: \"{state}\" }}\n  conditions: \"{condition}\"\n  actions:\n    - \
             action: light.turn_{state}\n      target: {{ entity_id: light.{follower} }}\n"
        )
    };
    rule("on") + &rule("off")
}

/// Two lamps follow each other, and begin in different states. The rules find
/// that out and rest, and later they work again.
#[tokio::test(start_paused = true)]
async fn two_lamps_that_follow_each_other_come_to_rest() -> TestResult {
    let text = follows("one", "two", "{{ true }}") + &follows("two", "one", "{{ true }}");
    let home = lamps(&text)?;
    let heard = home.heard_calls();
    // Both change at once: each of them now runs after the other.
    home.set("light.one", "off")?;
    home.set("light.two", "on")?;
    home.wait(30).await;
    let calls = heard.calls().len();
    assert!((20..=100).contains(&calls), "{calls}");
    // What was said last has counted, and the lamps are the same.
    let state = |lamp: &str| home.states.get(lamp).map(|lamp| lamp.state);
    assert_eq!(state("light.one"), state("light.two"));
    home.wait(120).await;
    assert_eq!(heard.calls().len(), 0);
    // A press is followed as ever.
    let is_on = |lamp: &str| home.states.is_state(lamp, "on");
    let new = if is_on("light.one") { "off" } else { "on" };
    home.set("light.one", new)?;
    home.set("light.two", new)?;
    home.wait(5).await;
    assert!(home.states.is_state("light.one", new) && home.states.is_state("light.two", new));
    Ok(())
}

/// The way for two lamps to go together: each rule looks first whether there is
/// still something to do.
#[tokio::test(start_paused = true)]
async fn two_lamps_go_together_with_a_look_at_the_other() -> TestResult {
    let other =
        |lamp: &str| format!("{{{{ not is_state('light.{lamp}', trigger.to_state.state) }}}}");
    let text = follows("one", "two", &other("one")) + &follows("two", "one", &other("two"));
    let home = lamps(&text)?;
    let heard = home.heard_calls();
    home.set("light.one", "off")?;
    home.set("light.one", "on")?;
    home.wait(5).await;
    assert!(home.states.is_state("light.two", "on"));
    assert_eq!(heard.calls().len(), 1);
    Ok(())
}

/// Somebody turns a knob, and a meter counts. Both start a rule as often as
/// they change, also one that switches something else.
#[tokio::test(start_paused = true)]
async fn a_knob_starts_a_rule_as_often_as_it_is_turned() -> TestResult {
    let text = r"
- id: knob
  mode: queued
  max: 200
  triggers: { trigger: state, entity_id: sensor.knob }
  actions:
    - action: test.go
    - action: light.turn_on
      target: { entity_id: light.two }
";
    let mut home = lamps(text)?;
    for turned in 0..100 {
        home.set("sensor.knob", &turned.to_string())?;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(home.called().await.len(), 100);
    Ok(())
}

/// A dial stands in the room whose lamps it switches. It is not switched
/// itself, and starts the rule as often as it is turned.
#[tokio::test(start_paused = true)]
async fn a_dial_in_the_room_of_its_lamp_is_not_switched() -> TestResult {
    for (action, dial) in [
        ("light.turn_on", "event.dial"),
        ("homeassistant.turn_on", "sensor.dial"),
        ("homeassistant.turn_on", "number.dial"),
        ("homeassistant.turn_on", "select.dial"),
        ("homeassistant.turn_on", "button.dial"),
    ] {
        let mut home = with_lamps()?;
        let kitchen = Kitchen::default();
        kitchen.has(&[dial, "light.two"]);
        home.states.set_places(kitchen);
        let text = format!(
            "- id: dial\n  mode: queued\n  max: 100\n  triggers: {{ trigger: state, entity_id: \
             {dial} }}\n  actions:\n    - action: test.go\n    - action: {action}\n      \
             target: {{ area_id: kitchen }}\n      continue_on_error: true\n"
        );
        add(&mut home, &text)?;
        for turned in 0..50 {
            home.set(dial, &turned.to_string())?;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(home.called().await.len(), 50, "{dial}");
        home.wait(30).await;
        home.set(dial, "again")?;
        home.wait(1).await;
        assert_eq!(home.called().await.len(), 1, "{dial}");
    }
    Ok(())
}

/// A rule switches many lamps, and another hears of each of them. That is no
/// circle, and a door that opens afterwards is heard as well.
#[tokio::test(start_paused = true)]
async fn many_lamps_at_once_are_each_heard() -> TestResult {
    let every_lamp = |lamps: &str| {
        format!("{{ trigger: state, entity_id: [{lamps}, binary_sensor.door], to: \"on\" }}")
    };
    let every_change = |_: &str| "{ trigger: event, event_type: state_changed }".to_owned();
    for trigger in [&every_lamp as &dyn Fn(&str) -> String, &every_change] {
        let mut home = with_lamps()?;
        home.set("binary_sensor.door", "off")?;
        home.set("binary_sensor.motion", "off")?;
        let lamps = row_of(&home, 25, "off")?;
        let trigger = trigger(&lamps);
        let text = format!(
            "- id: hears\n  mode: parallel\n  max: 100\n  triggers: {trigger}\n  actions: [{{ \
             action: test.go }}]\n"
        );
        add(&mut home, &text)?;
        // By hand, so that a rule for every change hears of the lamps only.
        let text = format!(
            "- id: all\n  triggers: {{ trigger: event, event_type: go }}\n  actions:\n    - \
             action: light.turn_on\n      target: {{ entity_id: [{lamps}] }}\n"
        );
        add(&mut home, &text)?;
        home.send("go", Value::Null);
        home.wait(5).await;
        assert_eq!(home.called().await.len(), 25, "{trigger}");
        home.wait(30).await;
        home.set("binary_sensor.door", "on")?;
        home.wait(1).await;
        assert_eq!(home.called().await.len(), 1, "{trigger}");
    }
    Ok(())
}

/// A dial dims a lamp, and a second lamp follows the first: also over a number
/// that is kept in between.
#[tokio::test(start_paused = true)]
async fn a_lamp_follows_another_that_is_dimmed_by_a_dial() -> TestResult {
    let dims = |id: &str, leader: &str, asked: &str| {
        format!(
            "- id: {id}\n  mode: queued\n  max: 100\n  triggers: {{ trigger: state, entity_id: \
             {leader} }}\n  actions:\n    - action: light.turn_on\n      target: {{ entity_id: \
             {id} }}\n      data: {{ brightness: \"{{{{ {asked} }}}}\" }}\n"
        )
    };
    let by_dial = dims("light.one", "sensor.dial", "trigger.to_state.state | int");
    let of_one = "trigger.to_state.attributes.brightness | int";
    let after_one = dims("light.two", "light.one", of_one);
    let kept = dims("light.kept", "sensor.dial", "trigger.to_state.state | int");
    let by_kept = dims("light.one", "light.kept", of_one);
    for text in [by_dial + &after_one, kept + &by_kept + &after_one] {
        let mut home = with_lamps()?;
        add(&mut home, &text)?;
        for turned in 1..=40 {
            home.set("sensor.dial", &turned.to_string())?;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        home.wait(5).await;
        assert_eq!(brightness(&home, "light.one"), Some(40));
        assert_eq!(brightness(&home, "light.two"), Some(40));
    }
    Ok(())
}

/// A rule writes down each run of another.
#[tokio::test(start_paused = true)]
async fn each_run_of_a_rule_can_be_written_down() -> TestResult {
    let mut home = with_lamps()?.with_entities();
    let text = r"
- id: knob
  alias: knob
  mode: queued
  max: 100
  triggers: { trigger: state, entity_id: sensor.knob }
  actions: [{ action: test.other }]
- id: writes
  alias: writes
  mode: queued
  max: 100
  triggers:
    trigger: event
    event_type: automation_triggered
    event_data: { name: knob }
  actions: [{ action: test.go }]
";
    add(&mut home, text)?;
    for turned in 0..50 {
        home.set("sensor.knob", &turned.to_string())?;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    home.wait(1).await;
    let called = home.called().await;
    let written = called.iter().filter(|name| *name == "test.go").count();
    assert_eq!(written, 50);
    Ok(())
}

/// A rule that turns its own lamp around, with a button and a smoke sensor
/// besides.
const AROUND: &str = r#"
- id: around
  mode: queued
  triggers:
    - { trigger: state, entity_id: light.one }
    - { trigger: state, entity_id: binary_sensor.smoke, id: other }
  actions:
    - if: "{{ trigger.id == 'other' }}"
      then: [{ action: test.go }]
      else: [{ action: light.toggle, target: { entity_id: light.one } }]
"#;

/// A home with that rule, whose lamp is at rest already.
async fn around() -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = with_lamps()?;
    let states = home.states.clone();
    let toggle = service_handler(move |_| {
        let states = states.clone();
        async move {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                let is_on = states.is_state("light.one", "on");
                let next = if is_on { "off" } else { "on" };
                states.async_set("light.one", next, BTreeMap::new(), false, None)
            });
            Ok(None)
        }
    });
    home.services
        .register("light", "toggle", toggle, None, SupportsResponse::None);
    home.set("light.one", "off")?;
    home.set("binary_sensor.smoke", "off")?;
    add(&mut home, AROUND)?;
    home.set("light.one", "on")?;
    home.wait(5).await;
    Ok(home)
}

/// While a rule rests, what has nothing to do with the circle starts it.
#[tokio::test(start_paused = true)]
async fn a_rest_holds_back_nothing_else() -> TestResult {
    let mut home = around().await?;
    let heard = home.heard_calls();
    home.wait(5).await;
    let calls = heard.calls().len();
    assert!(calls <= 6, "{calls}");
    home.set("binary_sensor.smoke", "on")?;
    home.wait(1).await;
    assert_eq!(home.called().await, ["test.go"]);
    Ok(())
}

/// A circle that nothing can end costs a start a second at first, and later one
/// a minute.
#[tokio::test(start_paused = true)]
async fn a_circle_without_an_end_stays_at_rest() -> TestResult {
    let home = around().await?;
    let heard = home.heard_calls();
    home.wait(600).await;
    let calls = heard.calls().len();
    assert!((5..=60).contains(&calls), "{calls}");
    home.wait(600).await;
    let calls = heard.calls().len();
    assert!((5..=20).contains(&calls), "{calls}");
    Ok(())
}

/// Motion switches eight lamps that say in three steps how bright they are. A
/// rule for the lamps and the smoke sensor hears all of it.
#[tokio::test(start_paused = true)]
async fn smoke_is_heard_while_lamps_are_dimmed() -> TestResult {
    let mut home = with_lamps()?;
    home.set("binary_sensor.motion", "off")?;
    home.set("binary_sensor.smoke", "off")?;
    let lamps = row_of(&home, 8, "off")?;
    let text = format!(
        "- id: motion\n  triggers: {{ trigger: state, entity_id: binary_sensor.motion }}\n  \
         actions:\n    - action: light.turn_on\n      target: {{ entity_id: [{lamps}] }}\n      \
         data: {{ steps: 3 }}\n- id: hears\n  mode: parallel\n  max: 100\n  triggers: {{ trigger: \
         state, entity_id: [{lamps}, binary_sensor.smoke] }}\n  actions: [{{ action: test.go }}]\n"
    );
    add(&mut home, &text)?;
    home.set("binary_sensor.motion", "on")?;
    home.wait(2).await;
    assert_eq!(home.called().await.len(), 24);
    home.set("binary_sensor.smoke", "on")?;
    home.wait(1).await;
    assert_eq!(home.called().await.len(), 1);
    Ok(())
}

/// "Good night" turns off 21 lamps, and the last of them turns off the
/// amplifier.
#[tokio::test(start_paused = true)]
async fn the_last_lamp_is_heard() -> TestResult {
    let mut home = with_lamps()?;
    let lamps = row_of(&home, 21, "on")?;
    let all_off = "{{ states.light | selectattr('state', 'eq', 'on') | list | count == 0 }}";
    let text = format!(
        "- id: night\n  triggers: {{ trigger: event, event_type: good_night }}\n  actions:\n    - \
         action: light.turn_off\n      target: {{ entity_id: [{lamps}] }}\n- id: amplifier\n  mode: \
         queued\n  max: 100\n  triggers: {{ trigger: state, entity_id: [{lamps}] }}\n  actions:\n    \
         - condition: template\n      value_template: \"{all_off}\"\n    - action: test.go\n"
    );
    add(&mut home, &text)?;
    home.send("good_night", Value::Null);
    home.wait(5).await;
    // Those that follow at once see that all are off as well.
    assert_eq!(
        home.called().await.last().map(String::as_str),
        Some("test.go")
    );
    Ok(())
}

/// A button on the wall is pressed very often, and two lamps go together. In
/// the end they are the same.
#[tokio::test(start_paused = true)]
async fn two_lamps_are_the_same_however_often_somebody_presses() -> TestResult {
    let other =
        |lamp: &str| format!("{{{{ not is_state('light.{lamp}', trigger.to_state.state) }}}}");
    let text = follows("one", "two", &other("one")) + &follows("two", "one", &other("two"));
    for pause in [10, 40, 90, 320] {
        let home = lamps(&text)?;
        for press in 0..31 {
            home.set("light.one", if press % 2 == 0 { "off" } else { "on" })?;
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
        home.wait(90).await;
        let state = |lamp: &str| home.states.get(lamp).map(|lamp| lamp.state);
        assert_eq!(state("light.one"), state("light.two"), "{pause}");
    }
    Ok(())
}

/// A lamp says in forty steps how bright it is. A rule that has switched it
/// hears the last of them after its rest, and another hears them all.
#[tokio::test(start_paused = true)]
async fn the_last_step_of_a_lamp_is_not_lost() -> TestResult {
    let mut home = with_lamps()?;
    home.set("light.one", "off")?;
    home.set("binary_sensor.motion", "off")?;
    let text = r#"
- id: own
  mode: parallel
  max: 100
  triggers:
    - { trigger: state, entity_id: binary_sensor.motion, id: motion }
    - { trigger: state, entity_id: light.one }
  actions:
    - if: "{{ trigger.id == 'motion' }}"
      then:
        - action: light.turn_on
          target: { entity_id: light.one }
          data: { steps: 40 }
      else:
        - action: test.go
          data: { bright: "{{ trigger.to_state.attributes.brightness }}" }
- id: other
  mode: parallel
  max: 100
  triggers: { trigger: state, entity_id: light.one }
  actions: [{ action: test.other }]
"#;
    add(&mut home, text)?;
    home.set("binary_sensor.motion", "on")?;
    home.wait(10).await;
    let (own, other): (Vec<_>, Vec<_>) =
        (home.calls().await.into_iter()).partition(|call| call.action == "test.go");
    assert_eq!(other.len(), 40);
    assert!((21..=23).contains(&own.len()), "{}", own.len());
    let last = own.last().ok_or("nothing was heard")?;
    assert_eq!(last.data["bright"], json!(39));
    Ok(())
}

/// Nothing is made up for somebody who has turned the rule off in the meantime,
/// nor when the lamp has changed since.
#[tokio::test(start_paused = true)]
async fn what_is_over_is_not_made_up_for() -> TestResult {
    let text = "- id: flash\n  mode: queued\n  triggers: { trigger: state, entity_id: light.one, \
                to: \"on\" }\n  actions:\n    - { action: light.turn_off, target: { entity_id: \
                light.one } }\n    - { action: light.turn_on, target: { entity_id: light.one } }\n";
    for is_turned_off in [true, false] {
        let mut home = with_lamps()?;
        home.set("light.one", "off")?;
        add(&mut home, text)?;
        home.set("light.one", "on")?;
        home.wait(20).await;
        let heard = home.heard_calls();
        if is_turned_off {
            assert!(home.engine.disable("flash") && home.engine.enable("flash"));
        } else {
            home.set("light.one", "off")?;
        }
        home.wait(90).await;
        assert_eq!(heard.calls().len(), 0, "{is_turned_off}");
    }
    Ok(())
}

/// Two rules send each other an event.
#[tokio::test(start_paused = true)]
async fn rules_that_send_each_other_events_come_to_rest() -> TestResult {
    let mut home = with_lamps()?;
    let sends = |id: &str, to: &str| {
        format!(
            "- id: {id}\n  triggers: {{ trigger: event, event_type: {id} }}\n  actions:\n    - \
             action: test.go\n    - delay: {{ milliseconds: 10 }}\n    - event: {to}\n"
        )
    };
    add(&mut home, &(sends("ping", "pong") + &sends("pong", "ping")))?;
    let heard = home.heard_calls();
    home.send("ping", Value::Null);
    let ends = tokio::time::timeout(Duration::from_secs(5), home.wait(1));
    ends.await?;
    let calls = heard.calls().len();
    assert!((20..=60).contains(&calls), "{calls}");
    home.wait(120).await;
    assert_eq!(heard.calls().len(), 0);
    drop(home.called().await);
    home.send("ping", Value::Null);
    home.wait(1).await;
    assert_ne!(home.called().await, NOTHING);
    Ok(())
}

/// A rule turns a group of lamps around whenever it changes.
#[tokio::test(start_paused = true)]
async fn a_circle_through_a_group_comes_to_rest() -> TestResult {
    let leader = |entity_id: &str, asked: &str| {
        format!(
            "- id: a {asked}\n  mode: queued\n  triggers: {{ trigger: state, entity_id: \
             {entity_id} }}\n  actions:\n    - action: light.turn_{{{{ 'off' if \
             trigger.to_state.state == 'on' else 'on' }}}}\n      target: {{ entity_id: {asked} \
             }}\n"
        )
    };
    for (heard_of, asked) in [
        ("light.one", "light.all"),
        ("light.all", "light.one"),
        ("light.one", "light.house"),
        ("light.house", "light.one"),
    ] {
        let mut home = with_lamps()?;
        let members = json!(["light.one", "light.two"]);
        for (id, state) in [("light.one", "off"), ("light.two", "off")] {
            home.set(id, state)?;
        }
        home.set_with("light.all", "off", &[("entity_id", members.clone())])?;
        // A group in which there is this one, and that one again.
        let house = json!(["light.all", "light.house"]);
        home.set_with("light.house", "off", &[("entity_id", house.clone())])?;
        // The group does what its lamps do, and they what it is asked for.
        let states = home.states.clone();
        let group = home.listen("state_changed", move |event| {
            if event.data["entity_id"] == "light.one" {
                let state = event.data["new_state"]["state"].as_str();
                let said = BTreeMap::from([("entity_id".to_owned(), members.clone())]);
                let _ = states.async_set("light.all", state.unwrap_or("off"), said, false, None);
                let said = BTreeMap::from([("entity_id".to_owned(), house.clone())]);
                let _ = states.async_set("light.house", state.unwrap_or("off"), said, false, None);
            } else if event.data["entity_id"] != "light.two" {
                let state = event.data["new_state"]["state"].as_str();
                let _ = states.async_set(
                    "light.one",
                    state.unwrap_or("off"),
                    BTreeMap::new(),
                    false,
                    None,
                );
            }
        });
        add(&mut home, &leader(heard_of, asked))?;
        let heard = home.heard_calls();
        home.set("light.one", "on")?;
        home.wait(30).await;
        let calls = heard.calls().len();
        assert!((20..=60).contains(&calls), "{heard_of}: {calls}");
        drop(group);
    }
    Ok(())
}

/// A rule runs a script, and that switches the lamp that starts the rule.
#[tokio::test(start_paused = true)]
async fn a_circle_through_a_script_comes_to_rest() -> TestResult {
    let mut home = with_lamps()?;
    home.set("light.one", "off")?;
    let run = service_handler({
        let home = home.script_home();
        move |call| {
            let home = home.clone();
            async move {
                let state = call.data["state"].as_str().unwrap_or("off");
                let step = Action::Service {
                    domain: "light".to_owned(),
                    service: format!("turn_{state}"),
                    data: json!({ "entity_id": ["light.one"] }),
                };
                let script = Script::new("around", vec![step]);
                script.run(&home, Some(call.context)).await.map(|()| None)
            }
        }
    });
    home.services
        .register("script", "around", run, None, SupportsResponse::None);
    let text = r#"
- id: around
  mode: queued
  triggers: { trigger: state, entity_id: light.one }
  actions:
    - action: script.around
      data: { state: "{{ 'off' if trigger.to_state.state == 'on' else 'on' }}" }
"#;
    add(&mut home, text)?;
    let heard = home.heard_calls();
    home.set("light.one", "on")?;
    home.wait(30).await;
    let calls = heard.calls().len();
    assert!((20..=120).contains(&calls), "{calls}");
    Ok(())
}

/// The second lamp is out of step for a moment, and somebody presses the switch
/// of the first twice right after that.
#[tokio::test(start_paused = true)]
async fn a_press_right_after_a_circle_is_followed_soon() -> TestResult {
    let text = follows("one", "two", "{{ true }}") + &follows("two", "one", "{{ true }}");
    for pause in 1..=12 {
        let home = lamps(&text)?;
        home.set("light.one", "off")?;
        home.set("light.two", "on")?;
        home.wait(pause).await;
        for _ in 0..2 {
            let is_on = home.states.is_state("light.one", "on");
            home.set("light.one", if is_on { "off" } else { "on" })?;
            home.wait(1).await;
        }
        home.wait(3).await;
        let state = |lamp: &str| home.states.get(lamp).map(|lamp| lamp.state);
        assert_eq!(state("light.one"), state("light.two"), "{pause}");
    }
    Ok(())
}

/// One of two lamps that follow each other is switched with all the others.
#[tokio::test(start_paused = true)]
async fn a_circle_through_all_lamps_comes_to_rest() -> TestResult {
    let with_all = follows("one", "two", "{{ true }}").replace("light.one }", "all }");
    let home = lamps(&(with_all + &follows("two", "one", "{{ true }}")))?;
    let heard = home.heard_calls();
    home.set("light.one", "off")?;
    home.set("light.two", "on")?;
    home.wait(30).await;
    let calls = heard.calls().len();
    assert!((20..=100).contains(&calls), "{calls}");
    home.wait(60).await;
    assert_eq!(heard.calls().len(), 0);
    let state = |lamp: &str| home.states.get(lamp).map(|lamp| lamp.state);
    assert_eq!(state("light.one"), state("light.two"));
    Ok(())
}

/// A home in which every loudspeaker is as loud as it is asked to be, and says
/// so 30 ms later.
fn with_speakers() -> Result<Home, Box<dyn std::error::Error>> {
    let home = with_lamps()?;
    let states = home.states.clone();
    let handler = service_handler(move |call| {
        let states = states.clone();
        async move {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                for speaker in asked(&states, &call) {
                    let mut said = attributes(&states, &speaker);
                    said.insert(VOLUME.to_owned(), call.data[VOLUME].clone());
                    let _ = states.async_set(&speaker, "on", said, false, None);
                }
            });
            Ok(None)
        }
    });
    home.services.register(
        "media_player",
        "volume_set",
        handler,
        None,
        SupportsResponse::None,
    );
    Ok(home)
}

const VOLUME: &str = "volume_level";

/// None of `speakers` is to be louder than 40.
fn limit(speakers: &str) -> String {
    format!(
        "- id: limit\n  triggers: {{ trigger: numeric_state, entity_id: [{speakers}], attribute: \
         volume_level, above: 40 }}\n  actions:\n    - action: media_player.volume_set\n      \
         target: {{ entity_id: \"{{{{ trigger.entity_id }}}}\" }}\n      data: {{ volume_level: 40 \
         }}\n"
    )
}

fn loudness(home: &Home, speaker: &str) -> u64 {
    let said = attributes(&home.states, speaker);
    said.get(VOLUME).and_then(Value::as_u64).unwrap_or(0)
}

/// Turns the ring of `speaker` so many steps up, one after each `pause`, and
/// says how loud it was at most.
async fn turns(home: &Home, speaker: &str, steps: usize, pause: u64) -> Result<u64, String> {
    let mut loudest = 0;
    for _ in 0..steps {
        let next = (loudness(home, speaker) + 2).min(100);
        moves(home, speaker, VOLUME, json!(next)).map_err(|error| error.to_string())?;
        loudest = loudest.max(next);
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
    Ok(loudest)
}

/// Somebody turns the ring of a loudspeaker, and a rule keeps it from being too
/// loud. The rule answers a person, and is there soon after the last step.
#[tokio::test(start_paused = true)]
async fn a_limit_holds_while_somebody_turns() -> TestResult {
    let mut home = with_speakers()?;
    let speaker = "media_player.speaker";
    moves(&home, speaker, VOLUME, json!(30))?;
    add(&mut home, &limit(speaker))?;
    let loudest = turns(&home, speaker, 60, 80).await?;
    assert!(loudest <= 70, "{loudest}");
    home.wait(2).await;
    assert_eq!(loudness(&home, speaker), 40);
    Ok(())
}

/// Two loudspeakers go together as well, by two rules, and so the one has said
/// something newer than what the limit has heard of the other. The limit counts
/// all the same, soon after the last step.
#[tokio::test(start_paused = true)]
async fn a_limit_counts_for_two_speakers_that_go_together() -> TestResult {
    let (one, two) = ("media_player.one", "media_player.two");
    let same = |leader: &str, follower: &str| {
        format!(
            "- id: {follower}\n  mode: queued\n  max: 100\n  triggers: {{ trigger: state, \
             entity_id: {leader}, attribute: volume_level }}\n  actions:\n    - action: \
             media_player.volume_set\n      target: {{ entity_id: {follower} }}\n      data: {{ \
             volume_level: \"{{{{ trigger.to_state.attributes.volume_level }}}}\" }}\n"
        )
    };
    let text = same(one, two) + &same(two, one) + &limit(&format!("{one}, {two}"));
    for (steps, pause) in [(60, 80), (100, 100)] {
        let mut home = with_speakers()?;
        for speaker in [one, two] {
            moves(&home, speaker, VOLUME, json!(38))?;
        }
        add(&mut home, &text)?;
        turns(&home, one, steps, pause).await?;
        home.wait(15).await;
        let loud = (loudness(&home, one), loudness(&home, two));
        assert_eq!(loud, (40, 40), "{steps} {pause}");
    }
    Ok(())
}

/// Each lamp is the warmer the darker it is, by one rule. Two sliders are moved,
/// one after the other or both at once, and each lamp has the colour that goes
/// with its last step.
#[tokio::test(start_paused = true)]
async fn each_lamp_has_the_colour_of_its_last_step() -> TestResult {
    let text = r#"
- id: warm
  mode: queued
  max: 100
  triggers:
    trigger: state
    entity_id: [light.one, light.two]
    attribute: brightness
  actions:
    - action: light.turn_on
      target: { entity_id: "{{ trigger.entity_id }}" }
      data: { color_temp: "{{ 500 - trigger.to_state.attributes.brightness }}" }
"#;
    // Another rule hears of another slider of the first lamp, and what that says
    // is no news about how bright the lamp is.
    let other = r"
- id: hears
  mode: queued
  max: 100
  triggers: { trigger: state, entity_id: light.one, attribute: tint }
  actions: [{ action: light.turn_on, target: { entity_id: light.one } }]
";
    for (text, pause, later) in [text.to_owned(), text.to_owned() + other]
        .iter()
        .flat_map(|text| [(333, 0), (333, 100), (100, 0), (100, 30)].map(|(a, b)| (text, a, b)))
    {
        let mut home = with_lamps()?;
        for lamp in ["light.one", "light.two"] {
            moves(&home, lamp, "brightness", json!(0))?;
        }
        add(&mut home, text)?;
        for step in 1..=30 {
            moves(&home, "light.one", "brightness", json!(step))?;
            tokio::time::sleep(Duration::from_millis(later)).await;
            moves(&home, "light.two", "brightness", json!(100 + step))?;
            tokio::time::sleep(Duration::from_millis(5)).await;
            moves(&home, "light.one", "tint", json!(step))?;
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
        home.wait(3).await;
        let warm = |lamp: &str| attributes(&home.states, lamp)["color_temp"].clone();
        let colours = (warm("light.one"), warm("light.two"));
        assert_eq!(colours, (json!(470), json!(370)), "{pause} {later}");
    }
    Ok(())
}

/// Two lamps are equally bright, by one rule for both or by one for each. What
/// was moved last counts, and nothing older comes back later.
#[tokio::test(start_paused = true)]
async fn two_lamps_are_as_bright_as_the_last_step() -> TestResult {
    let same = |id: &str, leaders: &str, followers: &str| {
        format!(
            "- id: {id}\n  mode: queued\n  max: 100\n  triggers: {{ trigger: state, entity_id: \
             [{leaders}], attribute: brightness }}\n  actions:\n    - action: light.turn_on\n      \
             target: {{ entity_id: [{followers}] }}\n      data: {{ brightness: \"{{{{ \
             trigger.to_state.attributes.brightness }}}}\" }}\n"
        )
    };
    let (one, two, both) = ("light.one", "light.two", "light.one, light.two");
    for text in [
        same("both", both, both),
        same("first", one, two) + &same("second", two, one),
    ] {
        let mut home = with_lamps()?;
        for lamp in [one, two] {
            moves(&home, lamp, "brightness", json!(0))?;
        }
        add(&mut home, &text)?;
        for step in 1..=30 {
            moves(&home, one, "brightness", json!(step))?;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        home.wait(3).await;
        let bright = |home: &Home| (brightness(home, one), brightness(home, two));
        assert_eq!(bright(&home), (Some(30), Some(30)));
        for step in 101..=110 {
            moves(&home, two, "brightness", json!(step))?;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        home.wait(4).await;
        let soon = bright(&home);
        assert_eq!(soon.0, soon.1);
        assert!(soon.0 >= Some(109), "{soon:?}");
        home.wait(120).await;
        assert_eq!(bright(&home), soon);
    }
    Ok(())
}

/// Lamps that take their time run after each other as well, and come to rest.
#[tokio::test(start_paused = true)]
async fn slow_lamps_come_to_rest() -> TestResult {
    for answer in [300, 500, 2000] {
        let mut home = with_lamps_after(answer)?;
        home.set("light.one", "on")?;
        home.set("light.two", "off")?;
        let text = follows("one", "two", "{{ true }}") + &follows("two", "one", "{{ true }}");
        add(&mut home, &text)?;
        home.set("light.one", "off")?;
        home.set("light.two", "on")?;
        home.wait(600).await;
        let state = |lamp: &str| home.states.get(lamp).map(|lamp| lamp.state);
        assert_eq!(state("light.one"), state("light.two"), "{answer}");
        let heard = home.heard_calls();
        home.wait(600).await;
        assert_eq!(heard.calls().len(), 0, "{answer}");
    }
    Ok(())
}

/// Somebody wants a lamp to blink. A rule that waits a second or more before it
/// goes on is in no hurry, and is left alone.
#[tokio::test(start_paused = true)]
async fn a_lamp_that_shall_blink_goes_on() -> TestResult {
    let delay = "- id: blink\n  mode: queued\n  triggers: { trigger: state, entity_id: light.one }\n  \
                 actions:\n    - delay: 1\n    - action: light.turn_{{ 'off' if \
                 trigger.to_state.state == 'on' else 'on' }}\n      target: { entity_id: light.one \
                 }\n";
    let lasting = |state: &str, next: &str| {
        format!(
            "- id: is {state}\n  triggers: {{ trigger: state, entity_id: light.one, to: \"{state}\", \
             for: 1 }}\n  actions:\n    - action: light.turn_{next}\n      target: {{ entity_id: \
             light.one }}\n"
        )
    };
    for text in [
        delay.to_owned(),
        lasting("on", "off") + &lasting("off", "on"),
    ] {
        let mut home = with_lamps()?;
        home.set("light.one", "off")?;
        add(&mut home, &text)?;
        home.set("light.one", "on")?;
        let heard = home.heard_calls();
        home.wait(600).await;
        let calls = heard.calls().len();
        assert!((570..=600).contains(&calls), "{calls}");
    }
    Ok(())
}

/// A rule answers an event with another of the same name. It hears each of
/// those that somebody else sends.
#[tokio::test(start_paused = true)]
async fn an_event_of_the_same_name_is_not_the_same() -> TestResult {
    let text = r"
- id: house
  mode: queued
  max: 100
  triggers: { trigger: event, event_type: house, event_data: { kind: knob } }
  actions:
    - action: test.go
    - event: house
      event_data: { kind: shown }
";
    let mut home = with_lamps()?;
    add(&mut home, text)?;
    for turned in 0..40 {
        home.send("house", json!({ "kind": "knob", "turned": turned }));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    home.wait(1).await;
    assert_eq!(home.called().await.len(), 40);
    Ok(())
}

/// A rule for every action that is called calls one itself.
#[tokio::test(start_paused = true)]
async fn a_rule_for_every_action_comes_to_rest() -> TestResult {
    let text = r"
- id: tells
  mode: queued
  triggers: { trigger: event, event_type: call_service }
  actions:
    - action: test.go
    - delay: { milliseconds: 10 }
";
    let mut home = with_lamps()?;
    add(&mut home, text)?;
    let heard = home.heard_calls();
    let call = || home.services.call("test", "other", None, None, false);
    call().await?;
    home.wait(60).await;
    let calls = heard.calls().len();
    assert!((20..=60).contains(&calls), "{calls}");
    call().await?;
    home.wait(1).await;
    assert!(heard.calls().len() > 1);
    Ok(())
}

/// A rule that triggers itself would wait for its own end, or end itself, again
/// and again. It goes on with the next step instead.
#[tokio::test(start_paused = true)]
async fn a_rule_that_triggers_itself_goes_on() -> TestResult {
    for mode in ["single", "restart", "queued", "parallel"] {
        let text = format!(
            "- id: itself\n  alias: itself\n  mode: {mode}\n  triggers: {{ trigger: event, \
             event_type: go }}\n  actions:\n    - action: automation.trigger\n      target: {{ \
             entity_id: automation.itself }}\n    - action: test.go\n"
        );
        let mut home = with_lamps()?.with_entities();
        add(&mut home, &text)?;
        for _ in 0..3 {
            home.send("go", Value::Null);
            home.wait(5).await;
            let calls = home.called().await.len();
            assert!((1..=10).contains(&calls), "{mode}: {calls}");
        }
    }
    Ok(())
}

/// Somebody plays with the slider for minutes, and a rule answers each step. It
/// is no circle, and the lamp has its colour soon after the last step.
#[tokio::test(start_paused = true)]
async fn a_slider_can_be_moved_for_minutes() -> TestResult {
    let text = r#"
- id: warm
  mode: queued
  max: 100
  triggers: { trigger: state, entity_id: light.one, attribute: brightness }
  actions:
    - action: light.turn_on
      target: { entity_id: light.one }
      data: { color_temp: "{{ 500 - trigger.to_state.attributes.brightness }}" }
"#;
    let mut home = with_lamps()?;
    moves(&home, "light.one", "brightness", json!(0))?;
    add(&mut home, text)?;
    for step in 0..600 {
        moves(&home, "light.one", "brightness", json!(1 + step % 200))?;
        tokio::time::sleep(Duration::from_millis(333)).await;
    }
    home.wait(3).await;
    let warm = attributes(&home.states, "light.one")["color_temp"].clone();
    assert_eq!(warm, json!(300));
    Ok(())
}

/// A third rule has something to do with the lamp as well, again and again. The
/// circle of the two others comes to rest all the same.
#[tokio::test(start_paused = true)]
async fn a_third_rule_does_not_hide_a_circle() -> TestResult {
    let mut home = around().await?;
    let third = "- id: third\n  mode: parallel\n  max: 100\n  triggers: { trigger: event, event_type: \
                 often }\n  actions: [{ action: test.other, target: { entity_id: light.one } }]\n";
    add(&mut home, third)?;
    let heard = home.heard_calls();
    for _ in 0..3_000 {
        home.send("often", Value::Null);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let calls = heard.calls().into_iter();
    let toggled = calls.filter(|(_, name, _)| name == "light.toggle").count();
    assert!((1..=130).contains(&toggled), "{toggled}");
    Ok(())
}

/// A rule locks up, and another has it do so once more when the lamp that it
/// has switched says so. Nobody waits for his own end there, whether the first
/// run is over by then or not.
#[tokio::test(start_paused = true)]
async fn a_rule_is_triggered_again_by_what_it_has_switched() -> TestResult {
    for (mode, rest, runs) in [
        ("queued", "", 2),
        ("restart", "", 2),
        ("queued", "    - delay: 3\n", 2),
        // The first one has begun, and the second takes its place.
        ("restart", "    - delay: 3\n", 1),
    ] {
        let text = format!(
            "- id: evening\n  alias: evening\n  mode: {mode}\n  triggers: {{ trigger: event, \
             event_type: go }}\n  actions:\n    - action: test.other\n    - action: \
             light.turn_off\n      target: {{ entity_id: light.one }}\n{rest}    - action: \
             test.go\n- id: again\n  triggers: {{ trigger: state, entity_id: light.one, to: \
             \"off\" }}\n  actions:\n    - action: automation.trigger\n      target: {{ entity_id: \
             automation.evening }}\n"
        );
        let mut home = with_lamps()?.with_entities();
        home.set("light.one", "on")?;
        add(&mut home, &text)?;
        home.send("go", Value::Null);
        home.wait(20).await;
        let called = home.called().await;
        let count = |name: &str| called.iter().filter(|called| *called == name).count();
        let expected = (2, runs);
        let counted = (count("test.other"), count("test.go"));
        assert_eq!(counted, expected, "{mode} {rest}: {called:?}");
    }
    Ok(())
}

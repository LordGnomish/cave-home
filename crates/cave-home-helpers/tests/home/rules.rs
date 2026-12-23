// SPDX-License-Identifier: Apache-2.0
//! Rules, as they stand in an `automations.yaml`, that use the helpers.

use crate::support::{Lived, TestResult, for_entity};
use serde_json::json;

const HOME: &str = r#"
input_boolean:
  guests: {name: Guests are here}
  music:
input_button:
  bell:
input_number:
  loud: {name: How loud, min: 0, max: 10, initial: 3}
input_select:
  mode: {options: [Home, Away]}
counter:
  rings:
timer:
  fan: {duration: "00:10:00"}
"#;

/// A press of the button turns a switch, counts and starts a timer, and the
/// end of the timer turns the switch back.
#[tokio::test]
async fn rules_use_helpers_and_hear_of_them() -> TestResult {
    let lived = Lived::new(HOME)?;
    lived.rules(
        r#"
- alias: "Somebody rings"
  triggers:
    - trigger: state
      entity_id: input_button.bell
  conditions:
    - condition: state
      entity_id: input_boolean.guests
      state: "on"
  actions:
    - action: input_boolean.turn_on
      target: {entity_id: input_boolean.music}
    - action: counter.increment
      target: {entity_id: counter.rings}
    - action: input_number.set_value
      target: {entity_id: input_number.loud}
      data: {value: 7}
    - action: timer.start
      target: {entity_id: timer.fan}
- alias: "The fan has run long enough"
  triggers:
    - trigger: event
      event_type: timer.finished
      event_data: {entity_id: timer.fan}
  actions:
    - action: input_boolean.turn_off
      target: {entity_id: input_boolean.music}
- alias: "Too loud"
  triggers:
    - trigger: numeric_state
      entity_id: input_number.loud
      above: 6
  actions:
    - action: input_select.select_next
      target: {entity_id: input_select.mode}
"#,
    )?;
    let bell = || lived.call("input_button.press", for_entity("input_button.bell"));
    bell().await?;
    lived
        .call("input_boolean.turn_on", for_entity("input_boolean.guests"))
        .await?;
    bell().await?;
    lived.becomes("timer.fan", "active").await?;
    assert_eq!(lived.state("counter.rings").as_deref(), Some("1"));
    assert_eq!(lived.state("input_boolean.music").as_deref(), Some("on"));
    lived.becomes("input_select.mode", "Away").await?;

    lived.hands.pass(std::time::Duration::from_secs(601));
    lived.becomes("input_boolean.music", "off").await?;
    assert_eq!(lived.state("timer.fan").as_deref(), Some("idle"));
    lived.stop().await
}

/// Two presses are two starts, however close they are.
#[tokio::test]
async fn every_change_of_a_helper_is_a_change_in_the_home() -> TestResult {
    let lived = Lived::new("counter: {a: {}}\n")?;
    let calls = (0..50).map(|_| lived.call("counter.increment", for_entity("counter.a")));
    for called in futures(calls).await {
        called?;
    }
    assert_eq!(lived.state("counter.a").as_deref(), Some("50"));
    lived.stop().await
}

/// All of `calls` at once.
async fn futures<F: Future>(calls: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut calls: Vec<_> = calls.map(Box::pin).collect();
    let mut answers = Vec::new();
    std::future::poll_fn(|context| {
        calls.retain_mut(|call| match call.as_mut().poll(context) {
            std::task::Poll::Ready(answer) => {
                answers.push(answer);
                false
            }
            std::task::Poll::Pending => true,
        });
        if calls.is_empty() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    answers
}

#[tokio::test]
async fn a_call_is_for_entities_rooms_or_all() -> TestResult {
    let lived =
        Lived::new("input_boolean: {a: {}, b: {}, c: {}}\ninput_number: {n: {min: 0, max: 1}}\n")?;
    let hall = lived.home.areas().create("Hall")?;
    let entities = lived.home.entities();
    entities.set_area("input_boolean.b", Some(&hall.id))?;
    entities.set_area("input_number.n", Some(&hall.id))?;
    let on = || {
        let states = lived.home.states().all(Some("input_boolean"));
        let on = states.into_iter().filter(|state| state.state == "on");
        on.map(|state| state.object_id).collect::<String>()
    };
    for (data, expected) in [
        (
            json!({"entity_id": ["input_boolean.a", "input_boolean.none"]}),
            "a",
        ),
        (json!({"area_id": hall.id}), "ab"),
        (json!({"entity_id": "all"}), "abc"),
    ] {
        lived.call("input_boolean.turn_on", data).await?;
        assert_eq!(on(), expected);
    }
    // The general service passes the call on.
    let data = json!({"entity_id": ["input_boolean.a", "input_boolean.b"]});
    lived.call("homeassistant.toggle", data).await?;
    assert_eq!(on(), "c");
    // What a helper of another kind is called, or nothing at all.
    let other = lived.call("input_boolean.turn_off", for_entity("input_number.n"));
    other.await?;
    assert_eq!(lived.state("input_number.n").as_deref(), Some("0.0"));
    let nobody = lived.call("input_boolean.turn_off", json!({})).await;
    let said = nobody.err().map(|error| error.to_string());
    let expected = "service validation error: input_boolean.turn_off needs an `entity_id`, an \
                    `area_id` or a `device_id`: whom it is for";
    assert_eq!(said.as_deref(), Some(expected));
    lived.stop().await
}

#[tokio::test]
async fn what_a_helper_cannot_do_is_said() -> TestResult {
    let lived = Lived::new("input_number: {a: {min: 1, max: 5}}\ntimer: {t: {}}\n")?;
    let data = json!({"entity_id": "input_number.a", "value": 7});
    let refused = lived.call("input_number.set_value", data).await;
    let said = refused.err().map(|error| error.to_string());
    assert_eq!(
        said.as_deref(),
        Some("input_number.a: 7 is not between 1 and 5")
    );
    let data = json!({"entity_id": "timer.t", "duration": 5});
    let refused = lived.call("timer.change", data).await;
    let said = refused.err().map(|error| error.to_string());
    let expected = "timer.t: it is not running, and only then its time can be changed";
    assert_eq!(said.as_deref(), Some(expected));
    lived.stop().await
}

/// A question has an answer for each entity.
#[tokio::test]
async fn a_plan_says_what_is_in_it() -> TestResult {
    let text = "schedule: {a: {name: A, monday: [{from: '07:00', to: '24:00', data: {x: 1}}]}}";
    let lived = Lived::new(text)?;
    let answer = lived
        .call("schedule.get_schedule", for_entity("schedule.a"))
        .await?;
    let monday = json!([{"from": "07:00:00", "to": "23:59:59.999999", "data": {"x": 1}}]);
    assert_eq!(
        answer.map(|answer| answer["schedule.a"]["monday"].clone()),
        Some(monday)
    );
    assert_eq!(lived.attribute("schedule.a", "x"), json!(1));
    lived.stop().await
}

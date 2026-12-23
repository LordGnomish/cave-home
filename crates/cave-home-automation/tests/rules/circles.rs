// SPDX-License-Identifier: Apache-2.0
//! Rules that start each other by way of the devices they switch.

use std::collections::BTreeMap;
use std::time::Duration;

use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;

use crate::forms::read;
use crate::support::{Home, TestResult};

/// A home with two lamps that do what they are asked for and say so 30 ms
/// later, one on and the other off, and with the rules of `text`.
fn lamps(text: &str) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::with(&["test.go"])?;
    for state in ["on", "off"] {
        let states = home.states.clone();
        let handler = service_handler(move |call| {
            let (states, lamp) = (states.clone(), call.data["entity_id"][0].clone());
            async move {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let lamp = lamp.as_str().unwrap_or_default();
                    states.async_set(lamp, state, BTreeMap::new(), false, None)
                });
                Ok(None)
            }
        });
        let service = format!("turn_{state}");
        home.services
            .register("light", &service, handler, None, SupportsResponse::None);
    }
    home.set("light.one", "on")?;
    home.set("light.two", "off")?;
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    Ok(home)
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
    home.wait(60).await;
    assert_eq!(heard.calls().len(), 0);
    // A press after the rest is followed as ever.
    let is_on = |lamp: &str| home.states.is_state(lamp, "on");
    home.wait(60).await;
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

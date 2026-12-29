// SPDX-License-Identifier: Apache-2.0
//! Scripts in a running home.

use crate::support::{Lived, Scratch, TestError, TestResult, for_entity, monday, until};
use cave_home_helpers::FILE_NAME;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::time::Duration;

/// The cases of `tests/compared/scripts.yaml`, and what Home Assistant has
/// shown after each step (`tools/compare.py`).
fn cases() -> Result<Vec<(Value, Vec<Value>)>, TestError> {
    let there: Value = serde_json::from_str(include_str!("../compared/scripts.json"))?;
    let manifest = include_str!("../../parity.manifest.toml");
    let mut lines = manifest.lines();
    let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
    let release = release.ok_or("no release")?.trim_matches('"');
    let from = format!("Home Assistant {release} (Apache-2.0)");
    if there["from"] != from {
        return Err(format!("the answers are from {}", there["from"]).into());
    }
    let cases = there["cases"].as_object().ok_or("no cases")?.values();
    let cases = cases.map(|case| {
        let shown = case["shown"].as_array().cloned().unwrap_or_default();
        (case["case"].clone(), shown)
    });
    Ok(cases.collect())
}

/// What `lived` shows, in the words of those answers, or what is there.
fn alike(shown: &Value) -> Value {
    let mut shown = shown["states"].clone();
    for state in shown
        .as_object_mut()
        .into_iter()
        .flat_map(|s| s.values_mut())
    {
        if let Some(attributes) = state["attributes"].as_object_mut() {
            // Which step runs is not said here.
            attributes.remove("last_action");
            // A home gives everything a name.
            attributes.remove("friendly_name");
            if let Some(last) = attributes.get_mut("last_triggered") {
                *last = json!(!last.is_null());
            }
        }
    }
    shown
}

/// What has happened there, without the number of a run: it leads to what a run
/// has done, step by step, and nobody writes that down here yet.
fn happened(there: &Value) -> Value {
    let mut events = there["events"].clone();
    for event in events.as_array_mut().into_iter().flatten() {
        if let Some(data) = event[1].as_object_mut() {
            data.remove("run_id");
        }
    }
    events
}

fn shown(lived: &Lived) -> Value {
    let states = lived.home.states().all(None).into_iter();
    let states = states.map(|state| {
        let shown = json!({"state": state.state, "attributes": state.attributes});
        (state.entity_id, shown)
    });
    alike(&json!({"states": states.collect::<serde_json::Map<_, _>>()}))
}

async fn play(case: &Value, there: &[Value]) -> TestResult {
    let name = case["name"].as_str().ok_or("no name")?;
    let scratch = Scratch::new()?;
    let before =
        json!({"version": 1, "states": case.get("before").cloned().unwrap_or_else(|| json!({}))});
    std::fs::write(scratch.path().join(FILE_NAME), before.to_string())?;
    let text = case["config"].as_str().ok_or("no config")?;
    let lived = Lived::with(text, monday(), scratch)?;
    let nothing = json!({});
    let steps = case["steps"].as_array().into_iter().flatten();
    for (number, (step, there)) in std::iter::once(&nothing)
        .chain(steps)
        .zip(there)
        .enumerate()
    {
        let mut error = false;
        if let Some(seconds) = step["pass"].as_u64() {
            lived.hands.pass(Duration::from_secs(seconds));
        } else if let Some(text) = step["reload"].as_str() {
            lived.helpers.reload(crate::support::config(text)?)?;
        } else if let Some(service) = step["call"].as_str() {
            let mut data = step.get("data").cloned().unwrap_or_else(|| json!({}));
            if let Some(id) = step.get("for") {
                data["entity_id"] = id.clone();
            }
            error = lived.call(service, data).await.is_err();
        }
        assert_eq!(error, there["error"] == true, "{name}, step {number}");
        // Nor does whoever calls something wait for longer there.
        assert_eq!(there["waits"], Value::Null, "{name}, step {number}");
        let expected = alike(there);
        let seen = Mutex::new(Value::Null);
        let is_so = || {
            *seen.lock() = shown(&lived);
            *seen.lock() == expected
        };
        if until(name, is_so).await.is_err() {
            let seen = seen.lock().clone();
            return Err(format!("{name}, step {number}:\n  {seen}\n  {expected}").into());
        }
        let heard: Vec<Value> = lived.heard.take().into_iter().map(|e| json!(e)).collect();
        assert_eq!(json!(heard), happened(there), "{name}, step {number}");
    }
    lived.stop().await
}

#[tokio::test]
async fn scripts_do_what_they_do_in_home_assistant() -> TestResult {
    let cases = cases()?;
    assert!(cases.len() > 5);
    for (case, there) in cases {
        play(&case, &there).await?;
    }
    Ok(())
}

const HOME: &str = r#"
input_boolean:
  a: {}
  b: {}
script:
  good_night:
    alias: Good night
    fields:
      lamp: {name: Lamp, description: The one that stays on, required: true, selector: {entity: {}}}
    sequence:
      - action: input_boolean.turn_on
        target: {entity_id: input_boolean.a}
      - wait_for_trigger:
          - trigger: state
            entity_id: input_boolean.b
            to: "on"
      - action: input_boolean.turn_off
        target: {entity_id: input_boolean.a}
"#;

/// A rule that calls a script by its name goes on when the script has ended.
#[tokio::test]
async fn a_rule_waits_for_a_script_it_calls_by_name() -> TestResult {
    let lived = Lived::new(HOME)?;
    lived.rules(
        r#"
- alias: "Evening"
  triggers: {trigger: event, event_type: evening}
  actions:
    - action: script.good_night
    - action: input_boolean.turn_off
      target: {entity_id: input_boolean.b}
"#,
    )?;
    let context = cave_home_hub::Context::new();
    let origin = cave_home_hub::EventOrigin::Local;
    lived
        .home
        .bus()
        .fire_parts("evening", json!({}), origin, context);
    lived.becomes("input_boolean.a", "on").await?;
    lived.becomes("script.good_night", "on").await?;
    lived
        .call("input_boolean.turn_on", for_entity("input_boolean.b"))
        .await?;
    lived.becomes("input_boolean.b", "off").await?;
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("off"));
    assert_eq!(lived.state("script.good_night").as_deref(), Some("off"));
    lived.stop().await
}

/// Whoever waits for a script that somebody turns off goes on.
#[tokio::test]
async fn a_script_that_is_turned_off_lets_go_of_those_who_wait() -> TestResult {
    let lived = Lived::new(HOME)?;
    let by_name = lived.call("script.good_night", json!({}));
    let turned_off = async {
        lived.becomes("script.good_night", "on").await?;
        lived
            .call("script.turn_off", for_entity("script.good_night"))
            .await
    };
    let (by_name, turned_off) = tokio::join!(by_name, turned_off);
    by_name?;
    turned_off?;
    assert_eq!(lived.state("script.good_night").as_deref(), Some("off"));
    lived.stop().await
}

#[tokio::test]
async fn what_a_script_cannot_do_yet_is_said() -> TestResult {
    let lived = Lived::new(HOME)?;
    let data = json!({"lamp": "light.a"});
    let said = |refused: Result<Option<Value>, TestError>| refused.err().map(|e| e.to_string());
    let refused = said(lived.call("script.good_night", data.clone()).await);
    let expected = "service validation error: script.good_night cannot be given `lamp`: the steps \
                    of a script cannot use values yet";
    assert_eq!(refused.as_deref(), Some(expected));
    let data = json!({"entity_id": "script.good_night", "variables": data});
    let refused = said(lived.call("script.turn_on", data).await);
    let expected = "service validation error: script.turn_on cannot be given `lamp`: the steps of \
                    a script cannot use values yet";
    assert_eq!(refused.as_deref(), Some(expected));
    assert_eq!(lived.state("script.good_night").as_deref(), Some("off"));
    lived.stop().await
}

/// The error of a step is that of the call that waits.
#[tokio::test]
async fn a_step_that_fails_ends_the_script() -> TestResult {
    let lived = Lived::new(
        "input_number: {n: {min: 0, max: 1}}\ninput_boolean: {a: {}}\nscript:\n  x:\n    \
         sequence:\n      - {action: input_number.set_value, target: {entity_id: input_number.n}, \
         data: {value: 5}}\n      - {action: input_boolean.turn_on, target: {entity_id: \
         input_boolean.a}}\n",
    )?;
    let failed = lived.call("script.x", json!({})).await;
    let said = failed.err().map(|error| error.to_string());
    assert_eq!(
        said.as_deref(),
        Some("input_number.n: 5 is not between 0 and 1")
    );
    lived.becomes("script.x", "off").await?;
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("off"));
    lived.stop().await
}

/// A script that runs when the home stops does nothing afterwards, and does
/// not run after the start.
#[tokio::test]
async fn a_script_ends_with_the_home() -> TestResult {
    let lived = Lived::new(HOME)?;
    lived
        .call("script.turn_on", for_entity("script.good_night"))
        .await?;
    lived.becomes("input_boolean.a", "on").await?;
    let lived = lived.restart(HOME, Duration::from_secs(1)).await?;
    assert_eq!(lived.state("script.good_night").as_deref(), Some("off"));
    assert!(
        lived
            .attribute("script.good_night", "last_triggered")
            .is_string()
    );
    let data = for_entity("input_boolean.b");
    lived.call("input_boolean.turn_on", data).await?;
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("on"));
    // One that is taken out of the file has no service any more.
    lived
        .helpers
        .reload(crate::support::config("input_boolean: {a: {}, b: {}}")?)?;
    assert!(!lived.home.services().has_service("script", "good_night"));
    assert_eq!(lived.state("script.good_night"), None);
    lived.stop().await
}

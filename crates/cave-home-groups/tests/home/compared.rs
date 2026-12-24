// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared`: what the groups show after each step has to be
//! what Home Assistant has shown (`tools/compare.py`).

use crate::support::{Lived, TestError, TestResult, read};
use serde_json::{Map, Value, json};

/// Whether two values are the same for whoever reads them: `3` and `3.0` are.
fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Number(one), Value::Number(other)) => match (one.as_f64(), other.as_f64()) {
            (Some(one), Some(other)) => (one - other).abs() < 1e-9,
            _ => one == other,
        },
        (Value::Array(one), Value::Array(other)) => {
            one.len() == other.len() && one.iter().zip(other).all(|(a, b)| is_same(a, b))
        }
        _ => one == other,
    }
}

fn differences(
    id: &str,
    ours: Option<(String, Map<String, Value>)>,
    theirs: &Value,
) -> Vec<String> {
    let Some((state, mut attributes)) = ours else {
        return vec![format!("{id} is not there")];
    };
    let mut told = Vec::new();
    let is_moment = theirs["state"]
        .as_str()
        .is_some_and(|state| state.starts_with("20") && state.contains('T'));
    if theirs["state"] != json!(state) && !is_moment {
        told.push(format!("{id} is {state} and not {}", theirs["state"]));
    }
    // What the home remembers of one that is away is for the home to say.
    if state == "unavailable" {
        return told;
    }
    for (name, value) in theirs["attributes"].as_object().into_iter().flatten() {
        let mut value = value.clone();
        // A set of Python has no order.
        let mut own = attributes.remove(name).unwrap_or_default();
        let is_made = theirs["attributes"]["auto"] == json!(true);
        if name == "event_types" || (is_made && name == "entity_id") {
            for value in [&mut value, &mut own] {
                if let Value::Array(all) = value {
                    all.sort_by_key(ToString::to_string);
                }
            }
        }
        if !is_same(&own, &value) {
            told.push(format!("{id}: `{name}` is {own} and not {value}"));
        }
    }
    let more = attributes.into_iter();
    told.extend(more.map(|(name, value)| format!("{id}: `{name}` is {value} and not there")));
    told
}

async fn play(case: &Value, shown: &[Value]) -> Result<Vec<String>, TestError> {
    let text = case["config"].as_str().ok_or("no text")?;
    let lived = Lived::new(text, &case["members"])?;
    let none = Vec::new();
    let steps = case["steps"].as_array().unwrap_or(&none);
    let mut told = Vec::new();
    for (number, expected) in shown.iter().enumerate() {
        if let Some(step) = number.checked_sub(1).and_then(|step| steps.get(step)) {
            if let Some(id) = step["state"].as_str() {
                let word = step["is"].as_str().ok_or("no state")?;
                lived.becomes(id, word, &step["attributes"])?;
            } else if let Some(id) = step["gone"].as_str() {
                lived.home.remove_entity(id)?;
            } else {
                let service = step["call"].as_str().ok_or("no step")?;
                let called = lived.call(service, step["data"].clone()).await;
                if called.is_err() != expected["error"].is_boolean() {
                    told.push(format!("step {number}: {called:?}"));
                }
            }
        }
        let expected = expected["states"].as_object().ok_or("no states")?;
        for (id, theirs) in expected {
            let ours = lived.home.states().get(id);
            let ours = ours.map(|ours| (ours.state, ours.attributes.into_iter().collect()));
            let differences = differences(id, ours, theirs).into_iter();
            told.extend(differences.map(|one| format!("step {number}: {one}")));
        }
        let ours = lived.home.own_entities("group");
        for id in ours.iter().filter_map(cave_home_hub::OwnEntity::id) {
            if !expected.contains_key(&id) {
                told.push(format!("step {number}: {id} is there"));
            }
        }
    }
    lived.stop().await?;
    Ok(told)
}

#[tokio::test]
async fn groups_are_what_they_are_in_home_assistant() -> TestResult {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../compared/groups.json"))?;
    let mut told = Vec::new();
    for one in &cases {
        let (case, name) = (&one["case"], &one["case"]["name"]);
        let Some(shown) = one["shown"].as_array() else {
            let read = read(case["config"].as_str().ok_or("no text")?);
            if read.is_ok() {
                told.push(format!("{name}: it is taken"));
            }
            continue;
        };
        let differences = play(case, shown).await?.into_iter();
        told.extend(differences.map(|one| format!("{name}, {one}")));
    }
    assert!(cases.len() > 20);
    assert!(told.is_empty(), "{told:#?}");
    Ok(())
}

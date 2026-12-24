// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared`: what the groups show after each step, and what
//! their members are asked for, has to be what it is in Home Assistant
//! (`tools/compare.py`). What is otherwise on purpose stands in the case, below
//! `here`, and has a row in docs/adr/ADR-040-otherwise-than-home-assistant.md.

use crate::support::{Lived, TestError, TestResult, read};
use cave_home_groups::sections;
use serde_json::{Map, Value, json};

const ANSWERS: &str = include_str!("../compared/groups.json");
const NUMBERS: &str = include_str!("../compared/numbers.json");
const WORDS: &str = include_str!("../compared/words.json");
/// These are compared where the calendars are.
const CALENDARS: &str = include_str!("../../../cave-home-calendar/tests/compared/groups.json");
const MANIFEST: &str = include_str!("../../parity.manifest.toml");

/// The release that is followed stands in the manifest, and nowhere else.
#[test]
fn the_answers_are_from_the_release_that_is_followed() -> TestResult {
    let mut lines = MANIFEST.lines();
    let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
    let release = release.ok_or("no release")?.trim_matches('"');
    let from = format!("Home Assistant {release} (Apache-2.0)");
    for answers in [ANSWERS, NUMBERS, WORDS, CALENDARS] {
        let answers: Value = serde_json::from_str(answers)?;
        assert_eq!(answers["from"], from);
    }
    Ok(())
}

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
        (Value::Object(one), Value::Object(other)) => {
            let is_there = |(name, a): (&String, &Value)| {
                let b = other.get(name);
                b.is_some_and(|b| is_same(a, b))
            };
            one.len() == other.len() && one.iter().all(is_there)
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

/// What each member of `case` has been asked for by the calls `heard`, of which
/// the first is the one for the group.
fn asked(case: &Value, heard: &[Value]) -> Value {
    let steps = case["steps"].as_array().into_iter().flatten();
    let later: Vec<&str> = steps.filter_map(|step| step["state"].as_str()).collect();
    let is_member = |id: &str| case["members"].get(id).is_some() || later.contains(&id);
    let mut asked = Map::new();
    for call in heard.iter().skip(1) {
        let mut told = call["service_data"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let whom = match told.remove("entity_id") {
            Some(Value::Array(ids)) => ids,
            Some(id) => vec![id],
            None => Vec::new(),
        };
        for id in whom.iter().filter_map(Value::as_str) {
            if is_member(id) {
                let calls = asked.entry(id).or_insert_with(|| json!([]));
                if let Value::Array(calls) = calls {
                    calls.push(json!([call["service"], told]));
                }
            }
        }
    }
    Value::Object(asked)
}

/// What Home Assistant has shown after a step, and `here` instead of that what
/// this home does on purpose. Both are never the same: then `here` has to go.
fn expected(there: &Value, here: &Value) -> Result<Value, TestError> {
    let mut expected = there.clone();
    for (id, state) in here["states"].as_object().into_iter().flatten() {
        if there["states"][id]["state"] == *state {
            return Err(format!("{id} is {state} there as well").into());
        }
        expected["states"][id]["state"] = state.clone();
    }
    for part in ["asked", "error"] {
        if let Some(own) = here.get(part) {
            if is_same(own, &there[part]) {
                return Err(format!("`{part}` is {own} there as well").into());
            }
            expected[part] = own.clone();
        }
    }
    Ok(expected)
}

async fn play(case: &Value, shown: &[Value]) -> Result<Vec<String>, TestError> {
    let text = case["config"].as_str().ok_or("no text")?;
    let lived = Lived::new(text, &case["members"])?;
    let none = Vec::new();
    let steps = case["steps"].as_array().unwrap_or(&none);
    let mut told = Vec::new();
    for (number, there) in shown.iter().enumerate() {
        let step = number.checked_sub(1).and_then(|step| steps.get(step));
        let here = step.map_or(&case["here"], |step| &step["here"]);
        let expected = expected(there, here).map_err(|why| format!("step {number}: {why}"))?;
        if let Some(step) = step {
            if let Some(id) = step["state"].as_str() {
                let word = step["is"].as_str().ok_or("no state")?;
                lived.becomes(id, word, &step["attributes"])?;
            } else if let Some(id) = step["gone"].as_str() {
                lived.home.remove_entity(id)?;
            } else {
                let service = step["call"].as_str().ok_or("no step")?;
                lived.heard.take();
                let called = lived.call(service, step["data"].clone()).await;
                if called.is_err() != (expected["error"] == json!(true)) {
                    told.push(format!("step {number}: {called:?}"));
                }
                let asked = asked(case, &lived.heard.take());
                let nothing = json!({});
                let theirs = expected.get("asked").unwrap_or(&nothing);
                if !is_same(&asked, theirs) {
                    told.push(format!(
                        "step {number}, {service}: {asked} and not {theirs}"
                    ));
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
    let answers: Value = serde_json::from_str(ANSWERS)?;
    let cases = answers["cases"].as_object().ok_or("no cases")?;
    let mut told = Vec::new();
    for (name, one) in cases {
        let case = &one["case"];
        // Refused there, or here on purpose.
        let is_refused = case["here"] == json!("refused");
        if is_refused && one["shown"] == json!("refused") {
            told.push(format!("{name}: it is refused there as well"));
        }
        let shown = one["shown"].as_array().filter(|_| !is_refused);
        let Some(shown) = shown else {
            let read = read(case["config"].as_str().ok_or("no text")?);
            if read.is_ok() {
                told.push(format!("{name}: it is taken"));
            }
            continue;
        };
        let differences = play(case, shown).await;
        let differences = differences.unwrap_or_else(|why| vec![why.to_string()]);
        told.extend(differences.into_iter().map(|one| format!("{name}, {one}")));
    }
    assert!(cases.len() > 40);
    assert!(told.is_empty(), "{told:#?}");
    Ok(())
}

/// Every kind of group with every setting, and each word that a setting can be.
#[test]
fn what_stands_in_a_file_can_be_what_it_can_be_in_home_assistant() -> TestResult {
    let words: Value = serde_json::from_str(WORDS)?;
    let mut told = Vec::new();
    for (kind, settings) in words["cases"].as_object().ok_or("no kinds")? {
        // Calendars and their groups are in cave-home-calendar.
        if kind == "calendar" {
            continue;
        }
        if !sections().contains(&kind.as_str()) && !["group", "notify"].contains(&kind.as_str()) {
            told.push(format!("there are no groups of `{kind}`"));
            continue;
        }
        for (setting, words) in settings.as_object().ok_or("no settings")? {
            // What is said about `setting` when it is `word`.
            let said = |word: &str| {
                let text = match (kind.as_str(), setting.as_str()) {
                    ("group", _) => format!("group: {{x: {{{setting}: {word}}}}}\n"),
                    (_, "platform") => format!("{kind}: {{platform: group}}\n"),
                    _ => format!("{kind}: {{platform: group, {setting}: {word}}}\n"),
                };
                let mut lines = read(&text).err().unwrap_or_default().into_iter();
                lines.find(|line| line.contains(&format!(": `{setting}` ")))
            };
            let words = words.as_array().ok_or("no words")?;
            for word in words.iter().filter_map(Value::as_str) {
                told.extend(said(word));
            }
            let other = said("something").unwrap_or_default();
            if other.contains("is not a field") || (!words.is_empty() && other.is_empty()) {
                told.push(format!("{kind}, {setting}: {other}"));
            }
        }
    }
    assert_eq!(told, [""; 0]);
    Ok(())
}

/// Whether two states are the same for whoever reads them. A nought keeps the sign
/// of the value before it there, and the last of the fifteen digits of a deviation
/// can be another one.
fn is_near(one: &str, other: &str) -> bool {
    let (Ok(a), Ok(b)) = (one.parse::<f64>(), other.parse::<f64>()) else {
        return one == other;
    };
    (a - b).abs() <= 1e-14 * a.abs().max(b.abs())
}

/// Two hundred times five sensors, and what each type makes of them.
#[tokio::test]
async fn numbers_are_what_they_are_in_home_assistant() -> TestResult {
    let answers: Value = serde_json::from_str(NUMBERS)?;
    let rounds = answers["cases"]["five sensors"].as_array();
    let rounds = rounds.ok_or("no numbers")?;
    let types: Vec<&String> = rounds[0]["there"]
        .as_object()
        .ok_or("no types")?
        .keys()
        .collect();
    assert!(types.len() >= 10);
    let ids: Vec<String> = (1..=5).map(|number| format!("sensor.s_{number}")).collect();
    let groups: Vec<Value> = types
        .iter()
        .map(|kind| {
            json!({"platform": "group", "type": kind, "name": kind, "ignore_non_numeric": true,
                "entities": ids})
        })
        .collect();
    // Every JSON is a YAML as well.
    let text = json!({ "sensor": groups }).to_string();
    let lived = Lived::new(&text, &json!({}))?;
    let mut told = Vec::new();
    for round in rounds {
        for (id, said) in ids
            .iter()
            .zip(round["said"].as_array().into_iter().flatten())
        {
            lived.becomes(id, said.as_str().ok_or("no state")?, &json!({}))?;
            // So that one is the last.
            std::thread::sleep(std::time::Duration::from_micros(2));
        }
        for kind in &types {
            let ours = lived.state(&format!("sensor.{kind}")).unwrap_or_default();
            let theirs = round["there"][kind.as_str()].as_str().ok_or("no state")?;
            if !is_near(&ours, theirs) {
                told.push(format!(
                    "{kind} of {} is {ours} and not {theirs}",
                    round["said"]
                ));
            }
        }
    }
    lived.stop().await?;
    assert!(told.is_empty(), "{told:#?}");
    Ok(())
}

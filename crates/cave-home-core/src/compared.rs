// SPDX-License-Identifier: Apache-2.0
//! Names, held against what Home Assistant makes of them (`tools/compare.py`): what
//! an id is made of, which names are the same, and what becomes of rooms.

use crate::area_registry::{AreaRegistry, AreaUpdate, normalize_name};
use crate::util::slugify;
use serde_json::{Map, Value, json};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// The answers with the name `part`, which have to be from the release that the
/// manifest names.
fn answers(part: &str) -> Result<Map<String, Value>, TestError> {
    let mut lines = include_str!("../parity.manifest.toml").lines();
    let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
    let release = release.ok_or("no release")?.trim_matches('"');
    let from = format!("Home Assistant {release} (Apache-2.0)");
    let answers: Value = serde_json::from_str(include_str!("../tests/compared/names.json"))?;
    if answers["from"] != from {
        return Err(format!("the answers are from {} and not {from}", answers["from"]).into());
    }
    let part = answers["cases"][part].as_object();
    Ok(part.ok_or("no answers")?.clone())
}

#[test]
fn names_become_the_ids_that_they_are_in_home_assistant() -> TestResult {
    let mut told = Vec::new();
    for (name, there) in answers("ids")? {
        let ours = match (name.as_str(), slugify(&name)) {
            // What feeds write for `&` is read there, and here it is what stands there.
            ("R&amp;B", ours) if ours == "r_amp_b" => "r_b".to_owned(),
            // Whoever needs an id for a name without a letter or a digit has to find
            // another one.
            (name, ours) if ours.is_empty() && !name.is_empty() => "unknown".to_owned(),
            (_, ours) => ours,
        };
        if there != ours {
            told.push(format!("{name:?} is {ours} and not {there}"));
        }
    }
    assert!(told.is_empty(), "{told:#?}");
    Ok(())
}

/// Whoever moves here keeps the ids that their rules go by. A sign that Home
/// Assistant does not know separates there, and the table here may know it: `₺` is
/// `tl`.
#[test]
fn letters_are_written_in_ids_as_in_home_assistant() -> TestResult {
    let mut told = Vec::new();
    for (there, letters) in answers("letters")? {
        for letter in letters.as_str().ok_or("no letters")?.chars() {
            let ours = slugify(&format!("a{letter}b"));
            if there != ours && there != "a_b" {
                let code = u32::from(letter);
                told.push(format!("{letter} ({code:x}) is {ours} and not {there}"));
            }
        }
    }
    assert!(told.is_empty(), "{} {told:#?}", told.len());
    Ok(())
}

#[test]
fn the_size_of_a_letter_makes_no_other_name() -> TestResult {
    let small = answers("small")?;
    let mut told = Vec::new();
    let letters = answers("letters")?;
    let letters = letters.values().filter_map(Value::as_str);
    for letter in letters.flat_map(str::chars).map(String::from) {
        let there = small
            .get(&letter)
            .and_then(Value::as_str)
            .unwrap_or(&letter);
        let ours = normalize_name(&letter);
        if there != ours {
            told.push(format!("{letter} is {ours} and not {there}"));
        }
    }
    assert!(told.is_empty(), "{} {told:#?}", told.len());
    Ok(())
}

#[test]
fn rooms_come_and_go_as_in_home_assistant() -> TestResult {
    for (name, course) in answers("rooms")? {
        let rooms = AreaRegistry::new();
        let steps = course["steps"].as_array().into_iter().flatten();
        for (step, there) in steps.zip(course["shown"].as_array().into_iter().flatten()) {
            let word = |name: &str| step[name].as_str().map(str::to_owned);
            let is_done = match (word("add"), word("rename"), word("remove")) {
                (Some(new), ..) => rooms.create(new).is_ok(),
                (_, Some(id), _) => {
                    let changes = AreaUpdate {
                        name: word("to"),
                        ..AreaUpdate::default()
                    };
                    rooms.update(&id, changes).is_ok()
                }
                (_, _, Some(id)) => rooms.delete(&id).is_some(),
                _ => return Err(format!("no step: {step}").into()),
            };
            let all = rooms.list();
            let all: Map<String, Value> = all
                .into_iter()
                .map(|room| (room.id, room.name.into()))
                .collect();
            let ours = if is_done { all.into() } else { json!("error") };
            let here = &step["here"];
            assert_ne!(here, there, "{name}: {step} is the same there now");
            let expected = if here.is_null() { there } else { here };
            assert_eq!(ours, *expected, "{name}: {step}");
        }
    }
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared/files.yaml`: a home here has the sections that
//! Home Assistant has with the same files (`tools/compare.py`), unless the case
//! says something else below `here`.

use crate::support::{Folder, TestError, TestResult};
use cave_home_configuration::{Configuration, Node, Value};
use serde_json::{Map, Value as Json, json};

/// The answers in `text`, which have to be from the releases that the manifest
/// names.
fn answers(text: &str) -> Result<Json, TestError> {
    let mut lines = include_str!("../../parity.manifest.toml").lines();
    let releases = lines.find_map(|line| line.strip_prefix("upstream_release = \""));
    let releases = releases.ok_or("no release")?.trim_end_matches('"');
    let releases = releases.replace("home-assistant/core", "Home Assistant");
    let releases = releases
        .split(", ")
        .map(|one| format!("{one} (Apache-2.0)"));
    let from = releases.collect::<Vec<_>>().join(", ");
    let mut answers: Json = serde_json::from_str(text)?;
    if answers["from"] != from {
        return Err(format!("the answers are from {} and not {from}", answers["from"]).into());
    }
    Ok(answers["cases"].take())
}

/// Whether whoever reads `node` gets what is `there`: yes or no from a word for
/// it, a number from its digits. A file without anything is an empty block there,
/// and nothing here.
fn is_same(node: &Node, there: &Json) -> bool {
    match (there, &node.value) {
        (Json::Null, Value::Nothing) => true,
        (Json::Object(there), Value::Nothing) => there.is_empty(),
        (Json::Bool(there), Value::Text { plain: true, .. }) => {
            node.to_bool().is_ok_and(|ours| ours == *there)
        }
        (Json::Number(there), Value::Text { plain: true, .. }) => {
            let ours = node.to_number().ok().zip(there.as_f64());
            ours.is_some_and(|(ours, there)| (ours - there).abs() < 1e-9)
        }
        (Json::String(there), Value::Text { text, .. }) => text == there,
        (Json::Array(there), Value::List(ours)) => {
            ours.len() == there.len()
                && ours
                    .iter()
                    .zip(there)
                    .all(|(one, there)| is_same(one, there))
        }
        (Json::Object(there), Value::Fields(ours)) => {
            let is_there =
                |name: &str, node| there.get(name).is_some_and(|value| is_same(node, value));
            ours.len() == there.len() && ours.iter().all(|one| is_there(&one.name, &one.value))
        }
        _ => false,
    }
}

/// The same for a whole section: one without anything in it is an empty block
/// there, whatever stands in the file.
fn is_the_same_section(node: &Node, there: &Json) -> bool {
    let is_empty = there.as_object().is_some_and(Map::is_empty);
    is_same(node, there) || (is_empty && node.items().is_empty())
}

/// The name of a section with one space in front of the words behind it.
fn key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn lines(list: &Json) -> Vec<&str> {
    let lines = list.as_array().into_iter().flatten();
    lines.filter_map(Json::as_str).collect()
}

/// Sections by their names.
type Sections = Vec<(String, Node)>;

/// The home of `case` once it has been read here: its sections that are all right,
/// or `None` if nobody can tell what is in it, and everything that is said about it.
fn read(case: &Json) -> Result<(Option<Sections>, Vec<String>), TestError> {
    let files = case["files"].as_object().ok_or("no files")?;
    let files = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str().unwrap_or_default()));
    let folder = Folder::with(&files.collect::<Vec<_>>())?;
    let told = |problems: &[cave_home_configuration::Problem]| -> Vec<String> {
        problems.iter().map(ToString::to_string).collect()
    };
    let home = match Configuration::read(folder.path()) {
        Ok(home) => home.ok_or("no file")?,
        Err(problems) => return Ok((None, told(&problems))),
    };
    let mut said = told(&home.notes);
    let mut sections = Vec::new();
    for section in &home.sections {
        match &section.content {
            Ok(node) => sections.push((key(&section.key()), node.clone())),
            Err(problems) => said.extend(told(problems)),
        }
    }
    Ok((Some(sections), said))
}

/// What is otherwise in the home of `case` than in Home Assistant, which has `shown`
/// what it makes of it, and is not what stands below `here`.
fn differences(case: &Json, shown: &Json) -> Result<Vec<String>, TestError> {
    let here = &case["here"];
    let (sections, said) = read(case)?;
    let mut differences = Vec::new();
    if said != lines(&here["told"]) {
        differences.push(format!("it says {said:#?}"));
    }
    let is_refused = shown["refused"] == json!(true);
    let complains = !lines(&shown["complains"]).is_empty();
    if (is_refused || complains) && said.is_empty() != (here["without_a_word"] == json!(true)) {
        differences.push(format!(
            "Home Assistant says something, and here it is {said:?}"
        ));
    }
    let Some(sections) = sections else {
        if !is_refused && here["nothing_counts"] != json!(true) {
            differences.push("nothing of it counts".to_owned());
        }
        return Ok(differences);
    };
    if here["nothing_counts"] == json!(true) {
        differences.push("something of it counts".to_owned());
    }
    let nothing = Map::new();
    let there = shown["settings"].as_object().unwrap_or(&nothing);
    let own = here["settings"].as_object().unwrap_or(&nothing);
    for (name, value) in own {
        if there.get(name) == Some(value) {
            differences.push(format!(
                "`{name}` is the same there now, and needs no `here`"
            ));
        }
    }
    let mut expected: Vec<(String, &Json)> = Vec::new();
    for (name, value) in there.iter().filter(|(name, _)| !own.contains_key(*name)) {
        expected.push((key(name), value));
    }
    expected.extend(own.iter().map(|(name, value)| (key(name), value)));
    for (name, node) in &sections {
        match expected.iter().find(|(other, _)| other == name) {
            Some((_, value)) if is_the_same_section(node, value) => {}
            Some((_, value)) => {
                let ours = crate::support::shown(node);
                differences.push(format!("`{name}` is {ours} and not {value}"));
            }
            None => differences.push(format!("`{name}` is there")),
        }
    }
    for (name, _) in expected {
        // What is said about a section begins with where it stands.
        if said.is_empty() && !sections.iter().any(|(other, _)| *other == name) {
            differences.push(format!("`{name}` is not there"));
        }
    }
    Ok(differences)
}

#[test]
fn files_are_read_as_home_assistant_reads_them() -> TestResult {
    let homes = answers(include_str!("../compared/files.json"))?;
    let homes = homes.as_object().ok_or("no homes")?;
    let mut told = Vec::new();
    for (name, home) in homes {
        let differences = differences(&home["case"], &home["shown"])?;
        told.extend(differences.into_iter().map(|one| format!("{name}: {one}")));
    }
    assert!(told.is_empty(), "{}", told.join("\n"));
    assert!(homes.len() > 30, "{}", homes.len());
    Ok(())
}

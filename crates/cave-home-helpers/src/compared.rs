// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared`, played with the helpers of this crate. What
//! they show after each step has to be what Home Assistant has shown
//! (`tools/compare.py`).

use crate::config::{Config, Text};
use crate::kinds::{Done, Due, Helper, KINDS, Saved};
use crate::reach::{self, Shown};
use crate::scene;
use crate::value;
use crate::when::{Now, Zone};
use crate::yaml;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use time::{Duration, OffsetDateTime, UtcOffset};

type TestResult = Result<(), Box<dyn Error>>;

/// A helper in a home that is played.
struct Unit {
    helper: Box<dyn Helper>,
    thing: crate::config::Thing,
    /// What it waits for, and when somebody looks at the clock next: after so
    /// much time.
    waits: Option<(Due, Duration)>,
}

/// A home without a home: only the time and the helpers.
struct Played {
    now: Now,
    passed: Duration,
    units: BTreeMap<String, Unit>,
    events: Vec<Value>,
}

fn moment(text: &str) -> Result<OffsetDateTime, Box<dyn Error>> {
    let (shown, offset) = value::date_time(text).ok_or("no moment")?;
    Ok(shown.assume_offset(offset.unwrap_or(UtcOffset::UTC)))
}

impl Played {
    fn after(&mut self, id: &str, done: &Done) {
        for (event, data) in &done.events {
            let mut data = data.clone();
            data.insert("entity_id".to_owned(), json!(id));
            self.events.push(json!([event, data]));
        }
        let (now, passed) = (self.now.moment, self.passed);
        if let Some(unit) = self.units.get_mut(id) {
            let due = unit.helper.due();
            if unit.waits.map(|(waits, _)| waits) != due {
                unit.waits = due.map(|due| {
                    let (Due::After(end) | Due::At(end)) = due;
                    (due, passed + (end - now).max(Duration::ZERO))
                });
            }
        }
    }

    fn load(&mut self, config: Config, before: &Map<String, Value>) -> TestResult {
        let mut gone = std::mem::take(&mut self.units);
        for thing in config.things {
            let id = format!("{}.{}", thing.domain, thing.object_id);
            let done = if let Some(mut unit) = gone.remove(&id) {
                let done = if unit.thing == thing {
                    Done::default()
                } else {
                    unit.helper.change(&thing.settings, &self.now)
                };
                unit.thing = thing;
                self.units.insert(id.clone(), unit);
                done
            } else {
                let saved: Option<Saved> = before
                    .get(&id)
                    .map(|saved| serde_json::from_value(saved.clone()))
                    .transpose()?;
                let mut helper = thing.settings.helper(&thing.key);
                let done = helper.begin(saved.as_ref(), &self.now);
                let unit = Unit {
                    helper,
                    thing,
                    waits: None,
                };
                self.units.insert(id.clone(), unit);
                done
            };
            self.after(&id, &done);
        }
        Ok(())
    }

    fn pass(&mut self, seconds: f64) {
        let end = self.passed + Duration::seconds_f64(seconds);
        loop {
            let waits = self.units.iter();
            let waits = waits.filter_map(|(id, unit)| Some((unit.waits?, id.clone())));
            let next = waits.min_by_key(|((_, at), _)| *at);
            let next = next.filter(|((_, at), _)| *at <= end);
            let step = next.as_ref().map_or(end, |((_, at), _)| *at);
            self.now.moment += step - self.passed;
            self.passed = step;
            let Some(((due, _), id)) = next else {
                return;
            };
            let (Due::After(moment) | Due::At(moment)) = due;
            let left = moment - self.now.moment;
            let Some(unit) = self.units.get_mut(&id) else {
                return;
            };
            if left.is_positive() {
                // The clock has been set back meanwhile.
                unit.waits = Some((due, step + left));
                continue;
            }
            unit.waits = None;
            let done = unit.helper.ring(&self.now);
            self.after(&id, &done);
        }
    }

    /// Calls `service` as `step` says. Returns the answer, if it has one.
    fn call(&mut self, name: &str, step: &Value) -> Result<Option<Value>, String> {
        let (domain, service) = name.split_once('.').ok_or("no service")?;
        let mut data = step["data"].as_object().cloned().unwrap_or_default();
        if let Some(target) = step.get("for") {
            data.insert("entity_id".to_owned(), target.clone());
        }
        let ids = match data.remove("entity_id").ok_or("for nobody")? {
            Value::Array(ids) => ids,
            one => vec![one],
        };
        let is_meant = |id: &str| ids == [json!("all")] || ids.contains(&json!(id));
        let first = ids[0].as_str().and_then(|id| id.split('.').next());
        let domain = match domain {
            "homeassistant" => first.unwrap_or_default(),
            domain => domain,
        };
        let kind = KINDS.iter().find(|kind| kind.domain == domain);
        let mut services = kind.ok_or("no kind")?.services.iter();
        let service = services.find(|known| known.name == service);
        let service = service.ok_or("no service")?;
        // The home refuses this before anybody is asked.
        if data
            .keys()
            .any(|name| !service.takes.contains(&name.as_str()))
        {
            return Err("an unknown field".to_owned());
        }
        let data = (service.check)(&data)?;
        let ids = self.units.keys().filter(|id| is_meant(id));
        let ids: Vec<String> = ids
            .filter(|id| id.split('.').next() == Some(domain))
            .cloned()
            .collect();
        let mut answers = Map::new();
        for id in ids {
            if let Some(unit) = self.units.get_mut(&id) {
                let done = unit.helper.serve(service.name, &data, &self.now)?;
                self.after(&id, &done);
                if let Some(answer) = done.answer {
                    answers.insert(id, answer);
                }
            }
        }
        Ok(service.answers.then_some(Value::Object(answers)))
    }

    fn show(&mut self) -> Map<String, Value> {
        let mut states = Map::new();
        for (id, unit) in &self.units {
            let mut shown = unit.helper.shown();
            for (name, value) in [
                ("friendly_name", &unit.thing.name),
                ("icon", &unit.thing.icon),
            ] {
                if let Some(value) = value {
                    shown.attributes.insert(name.to_owned(), json!(value));
                }
            }
            states.insert(id.clone(), json!(shown));
        }
        let events = std::mem::take(&mut self.events);
        Map::from_iter([
            ("states".to_owned(), Value::Object(states)),
            ("events".to_owned(), Value::Array(events)),
        ])
    }
}

fn read(text: &str) -> Result<Config, Vec<crate::Problem>> {
    Config::read(&[Text::configuration("configuration.yaml", text)])
}

/// What `case` shows after the start and after each step.
fn play(case: &Value) -> Result<Value, Box<dyn Error>> {
    let Ok(config) = read(case["config"].as_str().ok_or("no config")?) else {
        return Ok(json!("refused"));
    };
    let start = case["at"].as_str().unwrap_or("2026-03-02T10:00:00+00:00");
    let mut played = Played {
        now: Now {
            moment: moment(start)?,
            running: std::time::Duration::ZERO,
            zone: Zone::named(case["zone"].as_str().or(Some("UTC"))),
        },
        passed: Duration::ZERO,
        units: BTreeMap::new(),
        events: Vec::new(),
    };
    let nothing = Map::new();
    let before = case["before"].as_object().unwrap_or(&nothing);
    played.load(config, before)?;
    played.pass(0.0);
    let mut shown = vec![Value::Object(played.show())];
    for step in case["steps"].as_array().into_iter().flatten() {
        let mut more = Map::new();
        if let Some(seconds) = step["pass"].as_f64() {
            played.pass(seconds);
        } else if let Some(clock) = step["clock"].as_str() {
            played.now.moment = moment(clock)?;
        } else if let Some(text) = step["reload"].as_str() {
            let config = read(text).map_err(|problems| problems[0].to_string())?;
            played.load(config, &nothing)?;
        } else {
            match played.call(step["call"].as_str().ok_or("no call")?, step) {
                Ok(Some(answer)) => {
                    more.insert("answer".to_owned(), answer);
                }
                Ok(None) => {}
                Err(_) => {
                    more.insert("error".to_owned(), json!(true));
                }
            }
        }
        // What is due at this moment happens before anybody looks.
        played.pass(0.0);
        more.append(&mut played.show());
        shown.push(Value::Object(more));
    }
    Ok(Value::Array(shown))
}

/// Fails with the first of `others`.
fn none_differs(mut others: Vec<String>) {
    let count = others.len();
    others.truncate(9);
    assert!(count == 0, "{count} differ:\n{}", others.join("\n"));
}

#[test]
fn scenes_ask_for_what_they_ask_for_in_home_assistant() -> TestResult {
    let cases = include_str!("../tests/compared/scenes.yaml");
    let cases = yaml::read(cases).map_err(|(line, why)| format!("{line}: {why}"))?;
    let cases = cases.ok_or("no cases")?.json();
    let there: Value = serde_json::from_str(include_str!("../tests/compared/scenes.json"))?;
    let mut others = Vec::new();
    for case in cases.as_array().into_iter().flatten() {
        let name = case["name"].as_str().ok_or("no name")?;
        let there = there[name].as_array().into_iter().flatten();
        for there in there.filter_map(Value::as_object).flatten() {
            let (id, asked_there) = there;
            let wanted = scene::shown(&case["scene"][id]).ok_or("no state")?;
            let is: Option<Shown> = case["there"].get(id).map(|is| Shown {
                state: is["state"].as_str().unwrap_or_default().to_owned(),
                attributes: serde_json::from_value(is["attributes"].clone()).unwrap_or_default(),
            });
            let domain = id.split('.').next().unwrap_or_default();
            let calls =
                is.and_then(|is| reach::calls(domain, &is, &wanted, case["transition"].as_f64()));
            // A number is a number, with a point or without.
            let asked = json!(calls.unwrap_or_default()).to_string();
            let asked = asked.replace(".0", "").replace('"', "");
            let expected = asked_there.to_string().replace(".0", "").replace('"', "");
            if asked != expected {
                others.push(format!("{name}, {id}:\n  {asked}\n  {expected}"));
            }
        }
    }
    none_differs(others);
    Ok(())
}

#[test]
fn helpers_do_what_they_do_in_home_assistant() -> TestResult {
    let cases = include_str!("../tests/compared/helpers.yaml");
    let cases = yaml::read(cases).map_err(|(line, why)| format!("{line}: {why}"))?;
    let cases = cases.ok_or("no cases")?.json();
    let there: Value = serde_json::from_str(include_str!("../tests/compared/helpers.json"))?;
    let mut others = Vec::new();
    for case in cases.as_array().into_iter().flatten() {
        let name = case["name"].as_str().ok_or("no name")?;
        let (here, there) = (play(case)?, &there[name]);
        if let (Some(here), Some(there)) = (here.as_array(), there.as_array()) {
            for (number, (here, there)) in here.iter().zip(there).enumerate() {
                let parts =
                    ["error", "answer", "events"].map(|part| (part, &here[part], &there[part]));
                let ids = there["states"].as_object().into_iter().flatten();
                let states = ids.map(|(id, there)| (id.as_str(), &here["states"][id], there));
                for (part, here, there) in parts.into_iter().chain(states) {
                    if here != there {
                        others.push(format!(
                            "{name}, step {number}, {part}:\n  {here}\n  {there}"
                        ));
                    }
                }
                let count = |shown: &Value| shown["states"].as_object().map(Map::len);
                if count(here) != count(there) {
                    others.push(format!("{name}, step {number}: another number of entities"));
                }
            }
            if here.len() == there.len() {
                continue;
            }
        }
        if here != *there {
            others.push(format!("{name}: {here}, there {there}"));
        }
    }
    none_differs(others);
    Ok(())
}

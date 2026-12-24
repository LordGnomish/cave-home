// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared`, played with the helpers of this crate. What
//! they show after each step has to be what Home Assistant has shown
//! (`tools/compare.py`). What is otherwise on purpose stands in the case, below
//! `here`, and has a row in docs/adr/ADR-040-otherwise-than-home-assistant.md.

use crate::config::{Config, Text};
use crate::kinds::{Done, Due, Helper, KINDS, Saved};
use crate::reach::{self, Shown};
use crate::scene;
use crate::value;
use crate::when::{Now, Zone, iso};
use crate::yaml;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use time::{Duration, OffsetDateTime, UtcOffset};

type TestResult = Result<(), Box<dyn Error>>;

const MANIFEST: &str = include_str!("../parity.manifest.toml");
const HELPERS: &str = include_str!("../tests/compared/helpers.json");
const SCENES: &str = include_str!("../tests/compared/scenes.json");
const VALUES: &str = include_str!("../tests/compared/values.json");
const WORDS: &str = include_str!("../tests/compared/words.json");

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

    /// The home stands still for `seconds` and then has what is in `config`.
    fn restart(&mut self, seconds: f64, config: Config) -> TestResult {
        let units = std::mem::take(&mut self.units);
        let kept = units
            .iter()
            .map(|(id, unit)| (id.clone(), json!(unit.helper.kept())));
        let kept = kept.collect();
        drop(units);
        self.pass(seconds);
        self.load(config, &kept)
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
        } else if let Some(seconds) = step["restart"].as_f64() {
            let text = step["config"].as_str();
            let text = text.or_else(|| case["config"].as_str());
            let config = read(text.ok_or("no config")?);
            let config = config.map_err(|problems| problems[0].to_string())?;
            played.restart(seconds, config)?;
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

/// The answers in `text`, and that they are from the release that is followed,
/// which stands in the manifest and nowhere else.
fn answers(text: &str) -> Result<Value, Box<dyn Error>> {
    let mut answers: Value = serde_json::from_str(text)?;
    let mut lines = MANIFEST.lines();
    let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
    let release = release.ok_or("no release")?.trim_matches('"');
    let from = format!("Home Assistant {release} (Apache-2.0)");
    if answers["from"] != from {
        return Err(format!("the answers are from {} and not {from}", answers["from"]).into());
    }
    Ok(answers["cases"].take())
}

#[test]
fn scenes_ask_for_what_they_ask_for_in_home_assistant() -> TestResult {
    let cases = include_str!("../tests/compared/scenes.yaml");
    let cases = yaml::read(cases).map_err(|(line, why)| format!("{line}: {why}"))?;
    let cases = cases.ok_or("no cases")?.json();
    let there = answers(SCENES)?;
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
    let there = answers(HELPERS)?;
    let mut others = Vec::new();
    for case in cases.as_array().into_iter().flatten() {
        let name = case["name"].as_str().ok_or("no name")?;
        let (mut here, mut there) = (play(case)?, there[name].clone());
        // Nobody knows who comes first when all of them are asked at once.
        for step in [&mut here, &mut there]
            .into_iter()
            .filter_map(Value::as_array_mut)
            .flatten()
        {
            if let Some(events) = step["events"].as_array_mut() {
                events.sort_by_key(ToString::to_string);
            }
        }
        if let Some(own) = case.get("here") {
            if *own == there {
                others.push(format!("{name}: it is {own} there as well"));
            }
            there.clone_from(own);
        }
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
        if here != there {
            others.push(format!("{name}: {here}, there {there}"));
        }
    }
    none_differs(others);
    Ok(())
}

/// What a setting or a service is given, and what it becomes.
#[test]
fn a_value_is_what_it_is_in_home_assistant() -> TestResult {
    let mut others = Vec::new();
    let number = |number: f64| json!(number);
    for (kind, values) in answers(VALUES)?.as_object().ok_or("no kinds")? {
        for pair in values.as_array().ok_or("no values")? {
            let (value, there) = (&pair[0], &pair[1]);
            let text = value.as_str();
            let here = match kind.as_str() {
                "a length of time" => {
                    value::duration(value).map(|length| number(length.as_seconds_f64()))
                }
                "a time of day" => {
                    let time = text.and_then(value::time_of_day);
                    time.map(|time| json!(crate::when::clock(time)))
                }
                "a date" => {
                    let date = text.and_then(value::date);
                    date.map(|date| json!(crate::when::day(date)))
                }
                "a moment" => text.and_then(value::date_time).map(|(shown, offset)| {
                    let shown = iso(shown.assume_utc()).replace("+00:00", "");
                    let offset = offset.map(|offset| f64::from(offset.whole_seconds()));
                    json!([shown, offset])
                }),
                "yes or no" => value::yes_or_no(value).map(Value::from),
                "a number" => value::number(value).map(number),
                "a whole number" => value::whole(value).map(Value::from),
                "a text" => value::text(value).map(Value::from),
                "a picture" => value::icon(value).map(Value::from),
                other => return Err(format!("what is {other}?").into()),
            };
            if here.unwrap_or_default() != *there {
                others.push(format!("{kind}: {value} is {there} there"));
            }
        }
    }
    none_differs(others);
    Ok(())
}

/// Every kind with every setting and service it has there. What this home does not
/// have yet stands here, and below `[[unmapped]]` in the manifest.
#[test]
fn every_setting_and_every_service_is_here() -> TestResult {
    const NOT_YET: [&str; 6] = [
        "script, `trace`",
        "script, `fields`",
        "script, `variables`",
        "script.toggle, [\"variables\"]",
        "script.turn_off, [\"variables\"]",
        "script.turn_on, [\"variables\"]",
    ];
    let mut others = Vec::new();
    for (domain, there) in answers(WORDS)?.as_object().ok_or("no kinds")? {
        let kind = KINDS.iter().find(|kind| kind.domain == domain.as_str());
        let Some(kind) = kind else {
            others.push(domain.clone());
            continue;
        };
        for setting in there["settings"].as_array().ok_or("no settings")? {
            let setting = setting.as_str().ok_or("no name")?;
            let text = match domain.as_str() {
                "scene" => format!("scene: [{{name: A, entities: {{}}, {setting}: x}}]"),
                _ => format!("{domain}: {{a: {{{setting}: x}}}}"),
            };
            let told = read(&text).err().unwrap_or_default();
            let is_no_setting = |problem: &crate::Problem| {
                let told = problem.to_string();
                told.contains(&format!("`{setting}` is not a setting"))
                    || told.contains(&format!("`{setting}` cannot"))
            };
            if told.iter().any(is_no_setting) {
                others.push(format!("{domain}, `{setting}`"));
            }
        }
        for (name, takes) in there["services"].as_object().ok_or("no services")? {
            // The home reads its files at the start, and all of them at once.
            if name == "reload" {
                continue;
            }
            // Two are for no scene in particular, and one is offered by itself.
            let is_taken = |field: &&Value| {
                let field = field.as_str().unwrap_or_default();
                let data = json!({ field: "x" });
                let told = match name.as_str() {
                    "apply" => scene::applied(&data).err(),
                    _ => scene::created(&data).err(),
                };
                !told.unwrap_or_default().contains("does not take")
            };
            let services = kind.services.iter();
            let mut services = services.filter(|service| service.name == name.as_str());
            let ours = match (domain.as_str(), name.as_str()) {
                ("scene", "delete") => Some(json!([])),
                ("scene", "apply" | "create") => {
                    let fields = takes.as_array().into_iter().flatten();
                    Some(fields.filter(is_taken).cloned().collect())
                }
                _ => services.next().map(|service| {
                    let mut takes = service.takes.to_vec();
                    takes.sort_unstable();
                    json!(takes)
                }),
            };
            if ours.as_ref() != Some(takes) {
                others.push(format!("{domain}.{name}, {takes}"));
            }
        }
    }
    others.retain(|other| !NOT_YET.contains(&other.as_str()));
    none_differs(others);
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! Whole rules and what happens in a home, compared with Home
//! Assistant. The rules and the courses of events are ours
//! (`courses/*.txt`); which actions the release calls, when and with which
//! data was written down by `tests/tools/upstream.py` (`courses/*.json`).

use std::collections::BTreeMap;

use cave_home_automation::place::Place;
use cave_home_automation::rules::from_text;
use cave_home_automation::service::service_handler;
use cave_home_automation::{HassError, SupportsResponse};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::support::{Home, TestResult};

type Failed = Box<dyn std::error::Error>;

/// A course of events, in the form that `read` of `upstream.py` describes.
struct Course<'t> {
    name: &'t str,
    head: Vec<(&'t str, &'t str)>,
    rules: &'t str,
    steps: Vec<Step<'t>>,
}

/// So many milliseconds later something happens: a word, a name and what
/// follows.
struct Step<'t> {
    after: u64,
    what: Option<(&'t str, &'t str, &'t str)>,
}

fn courses(text: &str) -> Result<Vec<Course<'_>>, Failed> {
    let blocks = text.split("\n=== ").skip(1);
    blocks.map(course).collect()
}

fn course(block: &str) -> Result<Course<'_>, Failed> {
    let missing = "a course has rules and a course";
    let (head, rest) = block.split_once("\n--- rules\n").ok_or(missing)?;
    let (rules, steps) = rest.split_once("\n--- course\n").ok_or(missing)?;
    let mut lines = head.lines();
    let name = lines.next().unwrap_or_default();
    let head = lines.filter_map(|line| line.split_once(' ')).collect();
    let step = |line: &'_ str| -> Result<(u64, usize), Failed> {
        let after = line.split(' ').next().unwrap_or_default();
        let seconds: f64 = after.trim_start_matches('+').parse()?;
        let milliseconds = std::time::Duration::from_secs_f64(seconds).as_millis();
        Ok((u64::try_from(milliseconds)?, after.len()))
    };
    let steps = steps.trim().lines().map(|line| {
        let (after, length) = step(line)?;
        let what = line[length..].trim_start();
        let (word, rest) = what.split_once(' ').unwrap_or((what, ""));
        let (name, rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let what = (!word.is_empty()).then_some((word, name, rest));
        Ok(Step { after, what })
    });
    Ok(Course {
        name,
        head,
        rules,
        steps: steps.collect::<Result<_, Failed>>()?,
    })
}

type Attributes = Vec<(String, Value)>;

/// `on {"brightness": 3}` as a state and its attributes.
fn state_in(text: &str) -> Result<(&str, Attributes), Failed> {
    let (state, attributes) = match text.find(" {") {
        Some(at) => (&text[..at], serde_json::from_str(&text[at..])?),
        None => (text, Map::new()),
    };
    Ok((state, attributes.into_iter().collect()))
}

fn set(home: &Home, entity_id: &str, text: &str) -> TestResult {
    let (state, attributes) = state_in(text)?;
    let attributes: Vec<(&str, Value)> = attributes
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    home.set_with(entity_id, state, &attributes)
}

/// The data of a call, with the entities in one form: the release leaves one
/// that stands among the data as it is written.
fn plain(mut data: Value) -> Value {
    if data.is_null() {
        data = json!({});
    }
    if let Some(id) = data.get_mut("entity_id") {
        if id.is_string() {
            *id = json!([id.clone()]);
        }
    }
    data
}

/// What is called in a home here, as the release says it: the seconds since
/// the beginning, the action and its data.
async fn calls(course: &Course<'_>) -> Result<Value, Failed> {
    let head = |word: &str, other: &'static str| {
        let line = course.head.iter().find(|(name, _)| *name == word);
        line.map_or(other, |(_, value)| *value).to_owned()
    };
    let rules = match from_text(course.rules) {
        Ok(file) => file.rules,
        Err(problems) => {
            let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
            return Ok(json!(problems.join("; ")));
        }
    };
    let start = OffsetDateTime::parse(&head("start", "2026-01-14T12:00:00+00:00"), &Rfc3339)?;
    let actions = head("actions", "");
    let actions: Vec<&str> = actions.split_whitespace().collect();
    let mut home = Home::at(start, &head("zone", "UTC"), &actions)?.with_entities();
    for (word, value) in &course.head {
        if let ("place", Some((latitude, longitude))) = (*word, value.split_once(' ')) {
            let place = Place::new(latitude.parse()?, longitude.parse()?, 0.0)?;
            home.states.clock().set_place(Some(place));
        }
        match (*word, value.split_once(' ')) {
            ("state", Some((entity_id, state))) => set(&home, entity_id, state)?,
            ("answer", Some((name, answer))) => {
                let answer: Value = serde_json::from_str(answer)?;
                let is_error = answer == json!("error");
                let handler = service_handler(move |_| {
                    let answer = answer.clone();
                    async move {
                        if is_error {
                            return Err(HassError::msg("it does not work"));
                        }
                        Ok(Some(answer))
                    }
                });
                let supports = if is_error {
                    SupportsResponse::None
                } else {
                    SupportsResponse::Optional
                };
                let (domain, service) = name.split_once('.').ok_or("an action has a dot")?;
                home.services
                    .register(domain, service, handler, None, supports);
            }
            _ => {}
        }
    }
    let listening = home.heard_calls();
    for rule in rules {
        // A rule that is written down and read again is the same.
        let written = serde_json::to_string(&rule.config)?;
        home.add(serde_json::from_str(&written)?)?;
    }
    let mut moment = tokio::time::Instant::now();
    for step in &course.steps {
        moment += std::time::Duration::from_millis(step.after);
        tokio::time::sleep_until(moment).await;
        match step.what {
            Some(("set", entity_id, state)) => set(&home, entity_id, state)?,
            Some(("remove", entity_id, _)) => {
                home.states.async_remove(entity_id, None);
            }
            Some(("event", name, data)) => {
                let data = if data.is_empty() { "{}" } else { data };
                home.send(name, serde_json::from_str(data)?);
            }
            Some(("call", name, data)) => {
                let data = if data.is_empty() { "{}" } else { data };
                let (domain, service) = name.split_once('.').ok_or("an action has a dot")?;
                let data = Some(serde_json::from_str(data)?);
                // Nobody waits until a rule that is started so is done.
                let services = home.services.clone();
                let (domain, service) = (domain.to_owned(), service.to_owned());
                tokio::spawn(
                    async move { services.call(&domain, &service, data, None, false).await },
                );
            }
            Some(("start", ..)) => home.send("homeassistant_start", json!({})),
            Some(("stop", ..)) => home.send("homeassistant_stop", json!({})),
            _ => {}
        }
        // Everything that comes of it has its turn before time goes on.
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let calls = listening.calls();
    let calls = calls.into_iter().filter(|(_, name, _)| {
        !name.starts_with("automation.") && !name.starts_with("homeassistant.")
    });
    let began = start;
    Ok(calls
        .map(|(moment, name, data)| {
            let since = (moment - began).whole_milliseconds();
            json!([since, name, plain(data)])
        })
        .collect())
}

/// The same list with the time in milliseconds, and what happens at one
/// moment in one order: whose turn is first among several rules is chance.
fn in_order(calls: &Value) -> Result<Value, Failed> {
    let Some(calls) = calls.as_array() else {
        return Ok(calls.clone());
    };
    let mut by_moment: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for call in calls {
        let seconds = &call[0];
        let milliseconds = match seconds.as_f64() {
            Some(seconds) if seconds.is_sign_positive() && call[0].is_f64() => {
                u64::try_from(std::time::Duration::from_secs_f64(seconds + 0.000_4).as_millis())?
            }
            _ => seconds.as_u64().ok_or("a moment is a number")?,
        };
        let what = format!("{} {}", call[1], plain(call[2].clone()));
        by_moment.entry(milliseconds).or_default().push(what);
    }
    let mut ordered = Vec::new();
    for (moment, mut calls) in by_moment {
        calls.sort();
        ordered.extend(calls.into_iter().map(|call| json!([moment, call])));
    }
    Ok(ordered.into())
}

/// The same calls in the first full second that is not before their time.
fn in_full_seconds(calls: &Value) -> Value {
    let calls = calls.as_array().into_iter().flatten().cloned();
    let later = calls.map(|mut call| {
        call[0] = json!(call[0].as_f64().unwrap_or_default().ceil());
        call
    });
    later.collect()
}

/// Every course of `text` against what the release did in it.
async fn compare(text: &str, upstream: &str) -> TestResult {
    let upstream: Map<String, Value> = serde_json::from_str(upstream)?;
    let mut others = Vec::new();
    let courses = courses(text)?;
    for course in &courses {
        let expected = upstream.get(course.name).ok_or(course.name)?;
        // The clock of a home here goes by whole seconds, also for the sun.
        let by_the_sun = course.head.iter().any(|(word, _)| *word == "place");
        let expected = &if by_the_sun {
            in_full_seconds(expected)
        } else {
            expected.clone()
        };
        let ours = calls(course).await?;
        // What Home Assistant does not take any more goes on here, as before: with one
        // mistake a home would follow none of its rules.
        if *expected == "refused" {
            assert!(ours.is_array(), "{}: {ours}", course.name);
            continue;
        }
        if in_order(&ours)? != in_order(expected)? {
            others.push(format!("{}\n  is {ours}\n not {expected}\n", course.name));
        }
    }
    assert_eq!(courses.len(), upstream.len());
    let (count, all) = (others.len(), courses.len());
    assert!(others.is_empty(), "{count} of {all}\n{}", others.join("\n"));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_steps_of_a_rule() -> TestResult {
    compare(
        include_str!("courses/steps.txt"),
        include_str!("courses/steps.json"),
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn the_triggers_and_conditions_of_a_rule() -> TestResult {
    compare(
        include_str!("courses/triggers.txt"),
        include_str!("courses/triggers.json"),
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn the_rules_of_a_household() -> TestResult {
    compare(
        include_str!("courses/home.txt"),
        include_str!("courses/home.json"),
    )
    .await
}

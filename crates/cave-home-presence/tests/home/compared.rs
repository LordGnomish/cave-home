// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared/homes.yaml`: where devices and people are, who is
//! in which zone and who has come or gone has to be what it is in Home Assistant
//! (`tools/compare.py`). What a home here does otherwise on purpose is said where
//! it is compared, and has a row in
//! docs/adr/ADR-040-otherwise-than-home-assistant.md.

use crate::support::{Passed, Rig, TestError, TestResult, add_tablet};
use cave_home_automation::place::Place;
use cave_home_hub::Attributes;
use cave_home_presence::{Person, Phone, PresenceConfig, Seen, Zone};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::time::Duration;
use time::macros::datetime;

/// A phone is gone when it was not seen for so long.
const GONE: Duration = Duration::from_secs(15);

/// A device that another adapter shows.
const ROUTER: &str = "router";

fn text(value: &Value) -> Result<&str, TestError> {
    value.as_str().ok_or_else(|| "no text".into())
}

fn number(value: &Value) -> Result<f64, TestError> {
    value.as_f64().ok_or_else(|| "no number".into())
}

fn config(case: &Value) -> Result<PresenceConfig, TestError> {
    let zone = |zone: &Value| -> Result<Zone, TestError> {
        let circle = ["latitude", "longitude", "radius"].map(|name| number(&zone[name]));
        let [latitude, longitude, radius] = circle;
        let mut read = Zone::new(text(&zone["name"])?, latitude?, longitude?, radius?)?;
        read.is_passive = zone["passive"] == json!(true);
        Ok(read)
    };
    let devices = case["devices"].as_object().ok_or("no devices")?;
    let phones = devices.iter().filter(|(_, kind)| **kind != ROUTER);
    let phones = phones.map(|(id, _)| Phone {
        consider_home: GONE,
        ..Phone::new(id, id)
    });
    let people = case["people"].as_object().ok_or("no people")?;
    let people = people.iter().map(|(id, devices)| {
        let devices: Vec<String> = serde_json::from_value(devices.clone()).unwrap_or_default();
        Person {
            id: id.clone(),
            name: id.clone(),
            devices: devices
                .iter()
                .map(|device| format!("device_tracker.{device}"))
                .collect(),
            is_followed: true,
        }
    });
    let place = &case["place"];
    let zones = case["zones"].as_array().into_iter().flatten().map(zone);
    Ok(PresenceConfig {
        place: Some(Place::new(number(&place[0])?, number(&place[1])?, 0.0)?),
        zones: zones.collect::<Result<_, _>>()?,
        phones: phones.collect(),
        people: people.collect(),
        ..PresenceConfig::default()
    })
}

fn is_same(one: &Value, other: &Value) -> bool {
    match (one.as_f64(), other.as_f64()) {
        (Some(one), Some(other)) => (one - other).abs() < 1e-9,
        _ => one == other,
    }
}

/// What is otherwise about `id`, which is so `there` in the home of `case`, while
/// nobody knows where the people `unknown` are.
fn differences(
    rig: &Rig,
    id: &str,
    there: &Value,
    unknown: &[String],
    case: &Value,
) -> Vec<String> {
    let mut there = there.clone();
    let (domain, name) = id.split_once('.').unwrap_or_default();
    let names: &[&str] = match domain {
        "zone" => {
            // 0 there means as well that nobody knows. Here a rule for an empty
            // house does not run then (ADR-038).
            if there["state"] == "0" && !unknown.is_empty() {
                there["state"] = json!("unknown");
            }
            &[
                "persons",
                "device_trackers",
                "radius",
                "passive",
                "latitude",
                "longitude",
            ]
        }
        "person" => {
            // Whoever is at home because a device is in the network has no position
            // there any more. The rules here still go by one.
            let attributes = &mut there["attributes"];
            let is_by_network = attributes["in_zones"][0] == "zone.home";
            if is_by_network && attributes.get("latitude").is_none() {
                attributes["latitude"] = case["place"][0].clone();
                attributes["longitude"] = case["place"][1].clone();
            }
            &[
                "in_zones",
                "device_trackers",
                "source",
                "latitude",
                "longitude",
                "gps_accuracy",
            ]
        }
        // What else is said about it is a matter of the adapter that knows the router.
        _ if case["devices"][name] == ROUTER => &[],
        // A phone here can be in the network and have a position. So what it goes by
        // is said once it was seen.
        _ if there["state"] == "unknown" => &["in_zones"],
        _ => &[
            "in_zones",
            "tracking_type",
            "source_type",
            "latitude",
            "longitude",
            "gps_accuracy",
        ],
    };
    let state = rig.state(id);
    let mut told = Vec::new();
    if there["state"] != state {
        told.push(format!("{id} is {state} and not {}", there["state"]));
    }
    for name in names {
        let (ours, theirs) = (rig.attribute(id, name), &there["attributes"][name]);
        if !is_same(&ours, theirs) {
            told.push(format!("{id}: `{name}` is {ours} and not {theirs}"));
        }
    }
    told
}

/// A home of `homes.yaml` while it goes through its steps.
struct Course<'c> {
    rig: Rig,
    /// What kind each device is of.
    devices: &'c Map<String, Value>,
    /// Those that are in the network are seen again and again.
    in_network: BTreeSet<String>,
}

impl Course<'_> {
    /// Ten seconds later a device does what `step` says.
    async fn go(&mut self, step: &Value) -> TestResult {
        let name = text(&step["who"])?;
        let who = format!("device_tracker.{name}");
        let is_gone = step["network"] == json!(false);
        self.rig.hands.pass(Duration::from_secs(10));
        if is_gone {
            self.in_network.remove(&who);
        }
        for one in &self.in_network {
            self.rig.presence.report(one, Seen::OnNetwork)?;
        }
        if self.devices.get(name).is_some_and(|kind| *kind == ROUTER) {
            return self.say(&who, step);
        }
        if let Some(at) = step["at"].as_array() {
            let [latitude, longitude, accuracy] = [0, 1, 2].map(|part| number(&at[part]));
            let seen = Seen::At {
                latitude: latitude?,
                longitude: longitude?,
                accuracy: accuracy?,
            };
            self.rig.presence.report(&who, seen)?;
        } else if is_gone {
            self.rig.hands.pass(Duration::from_secs(6));
            self.rig.until(&who, "not_home").await?;
        } else {
            self.rig.presence.report(&who, Seen::OnNetwork)?;
            self.in_network.insert(who);
        }
        Ok(())
    }

    /// The router says where its device `who` is, or nothing at all.
    fn say(&self, who: &str, step: &Value) -> TestResult {
        let home = &self.rig.home;
        if step["answers"] == json!(false) {
            return Ok(home.set_available(who, false)?);
        }
        let is_there = step["network"] == json!(true);
        let state = if is_there { "home" } else { "not_home" };
        let attributes = Attributes::from([("source_type".to_owned(), ROUTER.into())]);
        Ok(home.report(who, state, attributes)?)
    }
}

fn is_unknown(states: &Value, id: &str) -> bool {
    states[id]["state"] == "unknown"
}

/// Who has to come or go in a step: as `there`, when the states were `before`, or
/// what the step says of a home `here`.
fn who_passes(there: &Value, before: &Value, here: &Value) -> Result<Vec<String>, TestError> {
    let lines = |list: &Value| -> Vec<String> {
        let lines = list.as_array().into_iter().flatten();
        let lines = lines.filter_map(Value::as_str);
        lines.map(str::to_owned).collect()
    };
    // Whoever is seen for the first time has come into the zone there. Here they may
    // have been in it before the home was started, and no rule greets them.
    let mut expected = lines(there);
    expected.retain(|line| {
        let who = line.split(' ').next().unwrap_or_default();
        !is_unknown(before, who)
    });
    if here["passed"].is_null() {
        return Ok(expected);
    }
    let own = lines(&here["passed"]);
    if own == expected {
        return Err("it is the same there now, and needs no `here`".into());
    }
    Ok(own)
}

async fn play(case: &Value, shown: &[Value]) -> Result<Vec<String>, TestError> {
    let start = (datetime!(2026-03-02 10:00 UTC), "UTC");
    let devices = case["devices"].as_object().ok_or("no devices")?;
    let mut course = Course {
        rig: Rig::new(start, config(case)?, "[]")?,
        devices,
        in_network: BTreeSet::new(),
    };
    for (name, _) in devices.iter().filter(|(_, kind)| **kind == ROUTER) {
        add_tablet(&course.rig.home, name)?;
    }
    let passed = Passed::listen(&course.rig.home);
    let mut told = Vec::new();
    let mut before = &json!({});
    let steps = case["steps"].as_array().ok_or("no steps")?;
    let nothing = json!({});
    let steps = std::iter::once(&nothing).chain(steps);
    for ((number, there), step) in shown.iter().enumerate().zip(steps) {
        if number > 0 {
            course.go(step).await?;
        }
        let states = there["states"].as_object().ok_or("no states")?;
        let people = states.keys().filter(|id| id.starts_with("person."));
        let people = people.filter(|id| is_unknown(&there["states"], id));
        let unknown: Vec<String> = people.cloned().collect();
        for (id, there) in states {
            let differences = differences(&course.rig, id, there, &unknown, case);
            let differences = differences.into_iter();
            told.extend(differences.map(|one| format!("step {number}: {one}")));
        }
        let ours = passed.take();
        match who_passes(&there["passed"], before, &step["here"]) {
            Ok(expected) if ours == expected => {}
            Ok(expected) => told.push(format!("step {number}: {ours:?} and not {expected:?}")),
            Err(why) => told.push(format!("step {number}: {why}")),
        }
        before = &there["states"];
    }
    course.rig.stop().await?;
    Ok(told)
}

#[tokio::test]
async fn everybody_is_where_they_are_in_home_assistant() -> TestResult {
    let answers: Value = serde_json::from_str(include_str!("../compared/homes.json"))?;
    let mut told = Vec::new();
    for (name, one) in answers["cases"].as_object().ok_or("no cases")? {
        let shown = one["shown"].as_array().ok_or("nothing shown")?;
        let differences = play(&one["case"], shown).await?;
        told.extend(differences.into_iter().map(|one| format!("{name}, {one}")));
    }
    assert!(told.is_empty(), "{told:#?}");
    Ok(())
}

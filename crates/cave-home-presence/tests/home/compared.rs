// SPDX-License-Identifier: Apache-2.0
//! The homes of `tests/compared/homes.yaml`: where devices and people are, who is
//! in which zone and who has come or gone has to be what it is in Home Assistant
//! (`tools/compare.py`). What a home here does otherwise on purpose is said where
//! it is compared, and has a row in
//! docs/adr/ADR-040-otherwise-than-home-assistant.md.

use crate::support::{Rig, TestError, TestResult};
use cave_home_automation::automation::places::{EVENT_ZONE_ENTERED, EVENT_ZONE_LEFT};
use cave_home_automation::place::Place;
use cave_home_hub::Event;
use cave_home_presence::{Person, Phone, PresenceConfig, Seen, Zone};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use time::macros::datetime;

/// A phone is gone when it was not seen for so long.
const GONE: Duration = Duration::from_secs(15);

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
    let phones = devices.keys().map(|id| Phone {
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

/// What is otherwise about `id`, which is so `there` while nobody knows where the
/// people `unknown` are. The home is at `place`.
fn differences(
    rig: &Rig,
    id: &str,
    there: &Value,
    unknown: &[String],
    place: &Value,
) -> Vec<String> {
    let mut there = there.clone();
    let domain = id.split('.').next().unwrap_or_default();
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
                attributes["latitude"] = place[0].clone();
                attributes["longitude"] = place[1].clone();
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

type Passed = Arc<Mutex<Vec<String>>>;

fn listen(rig: &Rig, passed: &Passed) -> [cave_home_hub::ListenerHandle; 2] {
    [(EVENT_ZONE_ENTERED, "enter"), (EVENT_ZONE_LEFT, "leave")].map(|(event_type, how)| {
        let passed = passed.clone();
        let note = move |event: &Event| {
            let [who, zone] = ["entity_id", "zone"].map(|name| event.data[name].as_str());
            let line = who
                .zip(zone)
                .map(|(who, zone)| format!("{who} {how} {zone}"));
            passed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(line);
        };
        rig.home.bus().async_listen_dyn(event_type, Arc::new(note))
    })
}

async fn play(case: &Value, shown: &[Value]) -> Result<Vec<String>, TestError> {
    let start = (datetime!(2026-03-02 10:00 UTC), "UTC");
    let rig = Rig::new(start, config(case)?, "[]")?;
    let passed = Passed::default();
    let listening = listen(&rig, &passed);
    let mut told = Vec::new();
    let mut in_network: BTreeSet<String> = BTreeSet::new();
    let mut before = &json!({});
    let steps = case["steps"].as_array().ok_or("no steps")?;
    for (number_of_step, there) in shown.iter().enumerate() {
        if let Some(step) = number_of_step
            .checked_sub(1)
            .and_then(|step| steps.get(step))
        {
            let who = format!("device_tracker.{}", text(&step["who"])?);
            rig.hands.pass(Duration::from_secs(10));
            if step["network"] == json!(false) {
                in_network.remove(&who);
            }
            // They are seen again and again.
            for one in &in_network {
                rig.presence.report(one, Seen::OnNetwork)?;
            }
            if let Some(at) = step["at"].as_array() {
                let [latitude, longitude, accuracy] = [0, 1, 2].map(|part| number(&at[part]));
                let seen = Seen::At {
                    latitude: latitude?,
                    longitude: longitude?,
                    accuracy: accuracy?,
                };
                rig.presence.report(&who, seen)?;
            } else if step["network"] == json!(true) {
                rig.presence.report(&who, Seen::OnNetwork)?;
                in_network.insert(who);
            } else {
                rig.hands.pass(Duration::from_secs(6));
                rig.until(&who, "not_home").await?;
            }
        }
        let states = there["states"].as_object().ok_or("no states")?;
        let is_unknown = |states: &Value, id: &str| states[id]["state"] == "unknown";
        let people = states.keys().filter(|id| id.starts_with("person."));
        let people = people.filter(|id| is_unknown(&there["states"], id));
        let unknown: Vec<String> = people.cloned().collect();
        let place = &case["place"];
        for (id, there) in states {
            let differences = differences(&rig, id, there, &unknown, place).into_iter();
            told.extend(differences.map(|one| format!("step {number_of_step}: {one}")));
        }
        // Whoever is seen for the first time has come into the zone there. Here they
        // may have been in it before the home was started, and no rule greets them.
        let expected = there["passed"].as_array().into_iter().flatten();
        let expected = expected.filter_map(Value::as_str).filter(|line| {
            let who = line.split(' ').next().unwrap_or_default();
            !is_unknown(before, who)
        });
        let expected: Vec<&str> = expected.collect();
        let mut ours = std::mem::take(&mut *passed.lock().unwrap_or_else(PoisonError::into_inner));
        ours.sort();
        if ours != expected {
            told.push(format!(
                "step {number_of_step}: {ours:?} and not {expected:?}"
            ));
        }
        before = &there["states"];
    }
    drop(listening);
    rig.stop().await?;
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

// SPDX-License-Identifier: Apache-2.0
//! The same messages, the same entities: compared with what Home Assistant
//! 2026.12.3 with `aioecowitt` 2026.6.0 makes of them.

use crate::support::{Hub, TestError, TestResult, answers};
use cave_home_garden::ecowitt::Heard;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The places behind the point that a value has here where the original shows all
/// that comes out of its conversion.
const ROUNDED: &str = "vpd";

fn number(text: &str) -> Option<f64> {
    text.parse().ok()
}

/// Whether two states say the same. `-0.0` is `0.0` here.
fn is_same(key: &str, ours: &str, theirs: &str) -> bool {
    if ours == theirs {
        return true;
    }
    let both = number(ours).zip(number(theirs));
    both.is_some_and(|(ours, theirs)| {
        let near = if key == ROUNDED { 0.051 } else { 0.0 };
        (ours - theirs).abs() <= near
    })
}

/// What this home has of the station `key`, by the end of the unique id.
fn there(hub: &Hub, key: &str) -> Result<BTreeMap<String, (String, Value)>, TestError> {
    let entities = hub.home.own_entities("ecowitt").into_iter();
    let start = format!("{key}-");
    let entities = entities.filter_map(|one| {
        let name = one.unique_id().strip_prefix(&start)?.to_owned();
        Some((name, one))
    });
    let there = entities.map(|(name, one)| {
        let id = one.id().ok_or("it is gone")?;
        let state = hub.home.states().get(&id).ok_or("it has no state")?;
        let mut attributes: Map<String, Value> = state.attributes.into_iter().collect();
        attributes.remove("friendly_name");
        // Only here: rain has the class of a leak and is none.
        let is_rain = name == "srain_piezo";
        assert_eq!(attributes.remove("danger"), is_rain.then_some(json!(false)));
        let all = json!({
            "entity_id": id, "name": one.name(), "state": state.state, "attributes": attributes,
        });
        Ok((name, (state.state, all)))
    });
    there.collect()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[tokio::test]
async fn every_entity_is_the_one_of_home_assistant() -> TestResult {
    let mut count = 0;
    for answer in answers()?
        .into_iter()
        .filter(|one| one.entities.is_object())
    {
        // A home of its own for each, as there: the ids are those of a new one.
        let hub = Hub::new()?;
        assert_eq!(hub.ear.hear(&answer.message), Heard::Taken);
        let ours = there(&hub, text(&answer.all["message"]["PASSKEY"]))?;
        let theirs = answer.entities.as_object().ok_or("no entities")?;
        let keys: Vec<&String> = ours.keys().collect();
        let mut expected: Vec<&String> = theirs.keys().collect();
        expected.sort();
        assert_eq!(keys, expected);
        let model = text(&answer.all["device"]["name"]);
        for (key, (state, all)) in &ours {
            let one = &theirs[key];
            assert!(
                is_same(key, state, text(&one["state"])),
                "{key}: {all} {one}"
            );
            assert_eq!(all["attributes"], one["attributes"], "{key}");
            assert_eq!(
                all["name"],
                format!("{model} {}", text(&one["name"])),
                "{key}"
            );
            count += 1;
        }
        let device = hub.home.devices().list();
        let [device] = &*device else {
            return Err(format!("{} devices", device.len()).into());
        };
        let info = json!({
            "name": device.name, "model": device.model,
            "manufacturer": device.manufacturer, "sw_version": device.sw_version,
        });
        assert_eq!(info, answer.all["device"]);
        hub.stop().await?;
    }
    assert!(count > 300, "{count}");
    Ok(())
}

#[tokio::test]
async fn the_weather_feels_as_in_home_assistant() -> TestResult {
    let hub = Hub::new()?;
    let mut count = 0;
    for answer in answers()?.into_iter().filter(|one| one.states.is_object()) {
        // One station that says one thing after the other.
        let mut message = answer.message;
        for (name, value) in &mut message {
            if name == "PASSKEY" {
                "5E005301".clone_into(value);
            }
        }
        assert_eq!(hub.ear.hear(&message), Heard::Taken);
        let ours = there(&hub, "5E005301")?;
        let theirs = answer.states.as_object().ok_or("no states")?;
        assert_eq!(ours.len(), theirs.len());
        for (key, state) in theirs {
            let ours = ours.get(key).map(|(state, _)| &**state).unwrap_or_default();
            assert!(
                is_same(key, ours, text(state)),
                "{key}: {ours} {state} {message:?}"
            );
        }
        count += 1;
    }
    assert_eq!(count, 150);
    hub.stop().await
}

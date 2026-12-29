// SPDX-License-Identifier: Apache-2.0
//! Devices of our own in the home, next to what Home Assistant shows of the same
//! ones, and what it tells them when somebody wants something.
//! `tests/tools/ask.py` has asked it (`asked/answers.json`).

use crate::classic::{self, Classic};
use crate::modern::{self, Fault, Modern};
use crate::recorded::{alike, is_left_out};
use crate::support::{Hub, TestError, TestResult};
use cave_home_shelly::ShellyDevice;
use serde_json::{Map, Value, json};
use std::time::Duration;

const CASES: &str = include_str!("asked/cases.json");
const ANSWERS: &str = include_str!("asked/answers.json");

type Fields = Map<String, Value>;

/// What only this home shows: a number that the app draws as a bar is one that
/// somebody wants to see (`SOURCES.md`).
const ONLY_HERE: [&str; 1] = ["sensor number:203-number_generic"];

enum Device {
    First(Classic),
    Later(Modern),
}

impl Device {
    /// The device `case`, which takes the orders `asked`.
    async fn plug_in(case: &Value, asked: &[Value]) -> Result<Self, TestError> {
        let mac = case["info"]["mac"].as_str().ok_or("no address")?;
        if let Some(values) = case["values"].as_array() {
            let mut model = classic::Model::new("EXAMPLE", mac);
            model.shelly = case["info"].clone();
            model.settings = case["settings"].clone();
            model.status = case["status"].clone();
            model.answers_messages = true;
            for value in values {
                let (block, name, unit, value) = serde_json::from_value(value.clone())?;
                model.values.push((block, name, unit, value));
            }
            return Ok(Self::First(Classic::plug_in(model).await?));
        }
        let mut model = modern::Model::new("example", "EXAMPLE", mac);
        model.info = case["info"].clone();
        model.config = case["config"].clone();
        model.status = case["status"].clone();
        model.components = case["components"].as_array().cloned().unwrap_or_default();
        let answers = case["answers"].as_object().into_iter().flatten();
        for (method, answer) in answers {
            let answer = Fault::Says(answer.clone());
            model.answers.insert(method.clone(), answer);
        }
        for order in asked.iter().filter_map(Value::as_array).flatten() {
            let method = order[0].as_str().ok_or("no method")?.to_owned();
            model.answers.insert(method, Fault::Says(json!({})));
        }
        Ok(Self::Later(Modern::plug_in(model).await?))
    }

    fn told(&self) -> Result<ShellyDevice, TestError> {
        match self {
            Self::First(device) => device.told(),
            Self::Later(device) => device.told(),
        }
    }

    fn orders(&self) -> Vec<Value> {
        match self {
            Self::First(device) => device.orders(),
            Self::Later(device) => device.orders(),
        }
    }
}

/// What is not the same here and in Home Assistant, a line for each.
fn differences(hub: &Hub, expected: &Fields) -> Vec<String> {
    let mut left = expected.clone();
    let mut lines = Vec::new();
    // Without the address of the device.
    let short = |id: &str| id.split_once('-').map_or(id, |(_, key)| key).to_owned();
    for entity in hub.home.entities().list() {
        let (domain, id) = (&entity.domain, &entity.unique_id);
        let key = short(id);
        let Some(theirs) = left.remove(&format!("{domain} {id}")) else {
            if !ONLY_HERE.contains(&format!("{domain} {key}").as_str()) {
                lines.push(format!("{domain} {key}: only here"));
            }
            continue;
        };
        let ours = json!({
            "state": hub.state(&entity.entity_id), "attributes": hub.attributes(&entity.entity_id),
        });
        let theirs = json!({"state": theirs["state"], "attributes": theirs["attributes"]});
        let (ours, theirs) = (alike(&key, ours), alike(&key, theirs));
        if ours != theirs {
            lines.push(format!("{domain} {key}: {ours} here and {theirs} there"));
        }
    }
    for id in left.keys() {
        let (key, domain) = (short(id), id.split(' ').next().unwrap_or_default());
        // Its other half says the same, as yes or no.
        let is_gas = domain == "sensor" && key == "sensor_0-gas";
        if !is_left_out(&key) && !is_gas {
            lines.push(format!("{domain} {key}: only there"));
        }
    }
    lines
}

/// `order` in the form that both have: every number is one with a point, and
/// what the device does anyway is left out. The buttons of a remote control are
/// pressed once: aioshelly says so in a word (`repeats`) that the page of the maker
/// calls another one, and this home does not say it.
fn plain(order: &Value) -> Value {
    let is_said_anyway = |(name, value): &(&String, &Value)| {
        (name.as_str() == "repeats" && **value == json!(1))
            || (name.as_str() == "after" && **value == json!(0))
    };
    match order {
        Value::Array(all) => all.iter().map(plain).collect(),
        Value::Object(all) => {
            let all = all.iter().filter(|one| !is_said_anyway(one));
            let all = all.map(|(name, value)| (name.clone(), plain(value)));
            Value::Object(all.collect())
        }
        Value::String(text) => text
            .parse::<f64>()
            .map_or_else(|_| json!(text), Value::from),
        value => value.as_f64().map_or_else(|| value.clone(), Value::from),
    }
}

/// Compare the device `case` with `answer`, and return what is not the same.
async fn compare(case: &Value, answer: &Value) -> Result<Vec<String>, TestError> {
    let asked = answer["asked"].as_array().cloned().unwrap_or_default();
    let device = Device::plug_in(case, &asked).await?;
    let hub = Hub::with(vec![device.told()?])?;
    let expected = answer["shown"].as_object().ok_or("nothing is shown")?;
    let mut lines = Vec::new();
    // It says one thing after the other.
    for _ in 0..150 {
        lines = differences(&hub, expected);
        if lines.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let orders = case["orders"].as_array().into_iter().flatten();
    for (order, expected) in orders.zip(&asked) {
        let (service, unique_id, data) =
            serde_json::from_value::<(String, String, Value)>(order.clone())?;
        let domain = service.split('.').next().unwrap_or_default();
        let mut entities = hub.home.entities().list().into_iter();
        let entity = entities.find(|one| one.unique_id == unique_id && one.domain == domain);
        let Some(entity) = entity else {
            lines.push(format!("{service}: there is no {unique_id}"));
            continue;
        };
        let before = device.orders().len();
        let answer = hub.call(&service, &entity.entity_id, data).await;
        let ours = Value::from(device.orders().split_off(before));
        if plain(&ours) != plain(expected) {
            lines.push(format!(
                "{order}: {ours} here ({answer:?}) and {expected} there"
            ));
        }
    }
    hub.stop().await?;
    Ok(lines)
}

#[tokio::test]
async fn a_device_of_ours_is_as_home_assistant_shows_it() -> TestResult {
    let cases: Fields = serde_json::from_str(CASES)?;
    let answers: Value = serde_json::from_str(ANSWERS)?;
    let mut lines = Vec::new();
    for (name, case) in &cases {
        let answer = &answers["devices"][name];
        let different = compare(case, answer).await;
        let different = different.map_err(|error| format!("{name}: {error}"))?;
        lines.extend(different.iter().map(|line| format!("{name}: {line}")));
    }
    assert!(lines.is_empty(), "{}", lines.join("\n"));
    Ok(())
}

/// A new release has to be asked before its number is written down.
#[test]
fn the_answers_are_those_of_the_releases_that_are_named() -> TestResult {
    let answers: Value = serde_json::from_str(ANSWERS)?;
    let manifest = include_str!("../../parity.manifest.toml");
    for (name, project) in [
        ("homeassistant", "home-assistant/core"),
        ("aioshelly", "home-assistant-libs/aioshelly"),
    ] {
        let release = answers["releases"][name].as_str().ok_or("no release")?;
        let named = format!("{project} {release}");
        assert!(manifest.contains(&named), "{named}");
    }
    Ok(())
}

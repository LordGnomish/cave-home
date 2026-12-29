// SPDX-License-Identifier: Apache-2.0
//! The same answers, the same entities: compared with Home Assistant 2026.12.3 and its
//! library `airgradient` 0.11.0.

use crate::support::{Desk, NEWER, OLDER, home, start};
use cave_home_energy::testing::{TestError, TestHome, TestResult};
use cave_home_hub::OwnEntity;
use serde_json::{Map, Value};
use std::path::Path;

const SERIAL: &str = "02005e005301";

/// The one that is ours.
const AIR: &str = "air";

fn answers() -> Result<Vec<Value>, TestError> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/airgradient/answers.json");
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[tokio::test]
async fn every_entity_is_the_one_of_home_assistant() -> TestResult {
    let answers = answers()?;
    assert_eq!(answers.len(), 40);
    for answer in answers {
        let is_newer = answer["is_newer"] == true;
        let desk = Desk::new(if is_newer { NEWER } else { OLDER }, &answer["said"]).await?;
        let home = home()?;
        let monitor = start(desk.config()?, &home)?;
        let entities = answer["entities"].as_object().ok_or("no entities")?;
        // One is there a moment before it says something.
        let says = |home: &TestHome, one: &OwnEntity| {
            let state = one.id().and_then(|id| home.state(&id));
            state.is_some_and(|state| state != "unavailable" && state != "unknown")
        };
        let count = entities.len() + usize::from(entities.contains_key("co2"));
        home.until("the monitor", |home| {
            let own = home.home.own_entities("airgradient");
            own.len() == count && own.iter().all(|one| says(home, one))
        })
        .await?;
        let device = home.home.devices().list();
        let device = device.first().cloned();
        assert_eq!(device.is_some(), count > 0);
        if let Some(device) = device {
            let model = answer["device"]["model"].as_str();
            assert_eq!(device.model.as_deref(), model);
            assert_eq!(device.manufacturer.as_deref(), Some("AirGradient"));
            let version = answer["device"]["sw_version"].as_str();
            assert_eq!(device.sw_version.as_deref(), version);
        }
        let name = answer["device"]["model"].as_str().unwrap_or("AirGradient");
        for one in home.home.own_entities("airgradient") {
            let key = one.unique_id().strip_prefix(&format!("{SERIAL}-"));
            let key = key.ok_or("another serial number")?;
            if key == AIR {
                continue;
            }
            let theirs = entities.get(key).ok_or_else(|| format!("{key} is new"))?;
            let state = home.home.states().get(&one.id().ok_or("gone")?);
            let state = state.ok_or("no state")?;
            let (ours, expected) = (state.state.parse::<f64>(), text(&theirs["state"]).parse());
            assert_eq!(ours, expected, "{key}: {theirs}");
            let mut attributes: Map<_, _> = state.attributes.into_iter().collect();
            attributes.remove("friendly_name");
            assert_eq!(Value::Object(attributes), theirs["attributes"], "{key}");
            let expected = text(&theirs["name"]).replacen("AirGradient", name, 1);
            assert_eq!(one.name().as_deref(), Some(&*expected));
        }
        monitor.stop().await;
        home.stop().await?;
    }
    Ok(())
}

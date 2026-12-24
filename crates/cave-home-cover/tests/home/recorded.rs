// SPDX-License-Identifier: Apache-2.0
//! What real boxes have said about their devices, and how Home Assistant shows
//! the same devices. Both are recorded there: see `recorded/README.md`.

use crate::support::{House, TestError, TestResult};
use cave_home_cover::somfy::Wish;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// Kinds that are shown in another way, and what is different.
const DIFFERENT: [(&str, &str); 5] = [
    ("RTSGeneric", "it is a gate until somebody says what it is"),
    ("OpenCloseGate4T", ONE_BUTTON),
    ("UpDownGarageDoor4T", ONE_BUTTON),
    ("CyclicGarageDoor", ONE_BUTTON),
    ("CyclicSwingingGateOpener", ONE_BUTTON),
];

const ONE_BUTTON: &str = "nobody moves it until the household has said that it wants that";

/// A speed can be chosen: the home has no word for that yet.
const SPEED: u64 = 256;

fn file(name: &str) -> Result<Value, TestError> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/home/recorded");
    Ok(serde_json::from_slice(&std::fs::read(folder.join(name))?)?)
}

/// What Home Assistant asks a device for, when somebody calls a service.
#[derive(Deserialize)]
struct Asked {
    setup: String,
    device: String,
    service: String,
    data: Value,
    command: String,
    parameters: Value,
}

#[tokio::test]
async fn real_devices_are_asked_as_by_home_assistant() -> TestResult {
    let asked: Vec<Asked> = serde_json::from_value(file("orders.json")?)?;
    let mut wrong = Vec::new();
    for one in &asked {
        let setup = file(&format!("{}.json", one.setup))?;
        let mut devices = setup["devices"].as_array().ok_or("no devices")?.clone();
        devices.retain(|device| device["deviceURL"] == *one.device);
        let mut parameters = one.parameters.clone();
        if one.device.starts_with("rts:") {
            // How long the box waits. Home Assistant has its client add that to
            // each command that takes one more (`default_rts_command_duration`).
            let commands = devices[0]["definition"]["commands"].as_array();
            let mut commands = commands.ok_or("no commands")?.iter();
            let command = commands.find(|command| command["commandName"] == *one.command);
            let takes = command.and_then(|command| command["nparams"].as_u64());
            let given = parameters.as_array_mut().ok_or("no parameters")?;
            if takes == Some(u64::try_from(given.len())? + 1) {
                given.push(json!(0));
            }
        }
        let house = House::set_up(devices, |config| {
            // The household has said that it wants that.
            let wish = Wish {
                one_button: one.command == "cycle",
                ..Wish::default()
            };
            config.wishes.insert(one.device.clone(), wish);
        })
        .await?;
        let entities = house.home.own_entities("overkiz");
        let own = entities.iter().find(|one| one.domain() == "cover");
        let id = own
            .and_then(cave_home_hub::OwnEntity::id)
            .ok_or("no cover")?;
        let service = format!("cover.{}", one.service);
        let result = house.call(&service, &id, one.data.clone()).await;
        let given = house.tahoma.orders();
        let expected = (one.device.clone(), one.command.clone(), parameters);
        if result.is_err() || given != [expected] {
            wrong.push(format!("{service} for {id}: {result:?}, {given:?}"));
        }
        house.stop().await?;
    }
    assert_eq!(wrong, [""; 0]);
    assert!(asked.len() > 70, "{}", asked.len());
    Ok(())
}

#[tokio::test]
async fn real_devices_look_as_in_home_assistant() -> TestResult {
    let expected: BTreeMap<String, BTreeMap<String, Value>> =
        serde_json::from_value(file("expected.json")?)?;
    let mut wrong = Vec::new();
    let mut seen = 0;
    for (name, covers) in expected {
        let setup = file(&format!("{name}.json"))?;
        let devices = setup["devices"].as_array().ok_or("no devices")?.clone();
        let widgets: BTreeMap<&str, &str> = devices
            .iter()
            .filter_map(|device| {
                let widget = &device["definition"]["widgetName"];
                let widget = device["widget"].as_str().or_else(|| widget.as_str());
                Some((device["deviceURL"].as_str()?, widget?))
            })
            .collect();
        let house = House::with(devices.clone()).await?;
        for (url, expected) in covers {
            let widget = widgets.get(&*url).ok_or("no such device")?;
            if DIFFERENT.iter().any(|(one, _)| one == widget) {
                continue;
            }
            seen += 1;
            let entities = house.home.own_entities("overkiz");
            let mut covers = entities.iter().filter(|one| one.domain() == "cover");
            let own = covers.find(|one| one.unique_id() == url);
            let id = own.and_then(cave_home_hub::OwnEntity::id);
            let id = id.unwrap_or_default();
            let shown = json!({
                "state": house.state(&id),
                "position": house.attribute(&id, "current_position"),
                "tilt": house.attribute(&id, "current_tilt_position"),
                "features": house.attribute(&id, "supported_features"),
                "device_class": house.attribute(&id, "device_class"),
            });
            let mut expected = expected;
            let features = expected["features"].as_u64().unwrap_or_default();
            expected["features"] = json!(features & !SPEED);
            if shown != expected {
                wrong.push(format!("{name} {widget}: {shown}, not {expected}"));
            }
        }
        house.stop().await?;
    }
    assert_eq!(wrong, [""; 0]);
    assert!(seen > 30, "{seen}");
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! What real boxes have said about their devices, and how Home Assistant shows
//! the same devices. Both are recorded there: see `recorded/README.md`.

use crate::support::{House, TestError, TestResult};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// Kinds that are shown in another way, and what is different.
const DIFFERENT: [(&str, &str); 16] = [
    ("PositionableDualRollerShutter", "nothing yet"),
    ("TiltOnlyVenetianBlind", "nothing yet"),
    ("UpDownSheerScreen", "nothing yet"),
    ("RTSGeneric", "it is a gate until somebody says what it is"),
    ("OpenCloseGate4T", "nothing yet"),
    ("UpDownGarageDoor4T", "nothing yet"),
    ("CyclicGarageDoor", "nothing yet"),
    ("CyclicSwingingGateOpener", "nothing yet"),
    ("SlidingDiscreteGateWithPedestrianPosition", "nothing yet"),
    ("DynamicPergola", "nothing yet"),
    ("DynamicVenetianBlind", "nothing yet"),
    ("DiscretePositionableGarageDoor", "nothing yet"),
    ("BioclimaticPergola", "nothing yet"),
    ("PositionableScreenUno", "nothing yet"),
    ("PositionableVenetianBlind", "nothing yet"),
    ("UpDownBioclimaticPergola", "nothing yet"),
];

/// A speed can be chosen: the home has no word for that yet.
const SPEED: u64 = 256;

fn file(name: &str) -> Result<Value, TestError> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/home/recorded");
    Ok(serde_json::from_slice(&std::fs::read(folder.join(name))?)?)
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
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(seen > 20, "{seen}");
    Ok(())
}

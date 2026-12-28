// SPDX-License-Identifier: Apache-2.0
//! What strips that somebody has have said about themselves, in the home, next to
//! what Home Assistant 2026.12.3 shows for the same recordings. The
//! README in `tests/recordings` says what it has changed in them.

use crate::strip::{Model, Strip, television};
use crate::support::{Hub, TestError, TestResult};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

const STRIPS: [&str; 5] = ["cct", "rgb", "rgb_single_segment", "rgb_websocket", "rgbw"];

fn read(folder: &str, name: &str) -> Result<Value, TestError> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings/home-assistant")
        .join(folder)
        .join(format!("{name}.json"));
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

fn recorded(name: &str) -> Result<Model, TestError> {
    let mut said = read("devices", name)?;
    let mut model = television();
    model.state = said["state"].take();
    model.info = said["info"].take();
    model.effects = said["effects"].take();
    model.palettes = said["palettes"].take();
    if said["presets"].is_object() {
        model.presets = said["presets"].take();
    }
    // Nobody has recorded how the strip is wired.
    model.config = json!({});
    Ok(model)
}

/// The same lights and no other, and of the strips of which Home Assistant shows
/// more, the light for the night, the numbers and the palettes. All have the same
/// state and the same attributes.
#[tokio::test]
async fn a_strip_is_as_home_assistant_shows_it() -> TestResult {
    for name in STRIPS {
        let strip = Strip::plug_in(recorded(name)?).await?;
        let hub = Hub::with(&[&strip])?;
        let expected = read("shown", name)?;
        let expected = expected.as_object().ok_or("nothing is shown")?;
        hub.until("everything is there", |hub| {
            expected.keys().all(|id| hub.state(id).is_some())
        })
        .await?;
        let mut ours = hub.shown();
        ours.retain(|(id, _)| id.starts_with("light.") || expected.contains_key(id));
        let ours: Map<String, Value> = ours
            .into_iter()
            .map(|(id, state)| {
                let shown = json!({ "state": state, "attributes": hub.attributes(&id) });
                (id, shown)
            })
            .collect();
        assert_eq!(&ours, expected, "{name}");
        hub.stop().await?;
    }
    Ok(())
}

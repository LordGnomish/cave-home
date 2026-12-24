// SPDX-License-Identifier: Apache-2.0
//! Dimmers and lamps with colours.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult, call};
use serde_json::{Value, json};
use std::time::Duration;

pub fn dimmer() -> Model {
    Model::new("shellyplus10v", "SNDM-00100WW", "00005E005321")
        .called("Table")
        .having(
            "light:0",
            json!({"name": null}),
            json!({"output": false, "brightness": 40.0, "source": "init"}),
        )
}

/// One lamp of each other kind.
fn colorful() -> Model {
    Model::new("shellyplusrgbwpm", "SNDC-0D4P10WW", "00005E005322")
        .called("Shelf")
        .having(
            "cct:0",
            json!({"name": "Whites", "ct_range": [2200, 6000]}),
            json!({"output": true, "brightness": 100.0, "ct": 2700}),
        )
        .having(
            "rgb:0",
            json!({"name": "Colors"}),
            json!({"output": true, "brightness": 50.0, "rgb": [255, 100, 0]}),
        )
        .having(
            "rgbw:0",
            json!({"name": "Both"}),
            json!({"output": true, "brightness": 20.0, "rgb": [200, 0, 40], "white": 100}),
        )
}

#[tokio::test]
async fn a_dimmer_is_as_bright_as_somebody_wants() -> TestResult {
    let table = Modern::plug_in(dimmer()).await?;
    let hub = Hub::with(vec![table.told()?])?;
    hub.until_it_is("light.table", "off").await?;
    assert_eq!(
        hub.attributes("light.table"),
        json!({
            "supported_color_modes": ["brightness"], "color_mode": null, "brightness": null,
            "supported_features": 32, "friendly_name": "Table",
        })
    );
    hub.call("light.turn_on", "light.table", json!({"brightness": 128}))
        .await?;
    hub.until_it_has("light.table", "brightness", json!(128))
        .await?;
    assert_eq!(
        table.asked_for("Light.Set"),
        [json!({"id": 0, "on": true, "brightness": 50})]
    );
    assert_eq!(
        hub.attribute("light.table", "color_mode"),
        json!("brightness")
    );
    // On as it was, off, and somebody at the wall.
    hub.call("light.turn_off", "light.table", json!({})).await?;
    hub.until_it_is("light.table", "off").await?;
    hub.call("light.toggle", "light.table", json!({})).await?;
    hub.until_it_has("light.table", "brightness", json!(128))
        .await?;
    table.changes("light:0", json!({"brightness": 100.0}));
    hub.until_it_has("light.table", "brightness", json!(255))
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn a_finger_on_a_slider_costs_a_handful_of_messages() -> TestResult {
    let table = Modern::plug_in(dimmer()).await?;
    let hub = Hub::with(vec![table.told()?])?;
    hub.until_it_is("light.table", "off").await?;
    let slow = Fault::Slow(Duration::from_millis(100));
    table.with(|model| model.answers.insert("Light.Set".to_owned(), slow));
    let mut moves = tokio::task::JoinSet::new();
    for step in 1..=50 {
        let data = json!({"entity_id": "light.table", "brightness": step * 5});
        moves.spawn(call(hub.home.clone(), "light.turn_on".to_owned(), data));
        tokio::task::yield_now().await;
    }
    while let Some(answer) = moves.join_next().await {
        // Everybody hears what became of it.
        answer??;
    }
    let asked = table.asked_for("Light.Set");
    assert!((2..=5).contains(&asked.len()), "{asked:?}");
    // Where the finger was last is what counts.
    hub.until_it_has("light.table", "brightness", json!(250))
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn lamps_with_colours_say_which_they_have() -> TestResult {
    let shelf = Modern::plug_in(colorful()).await?;
    let hub = Hub::with(vec![shelf.told()?])?;
    hub.until_it_is("light.whites", "on").await?;
    let shown = |id: &str, names: &[&str]| -> Value {
        names.iter().map(|name| hub.attribute(id, name)).collect()
    };
    // The colours are what `homeassistant/util/color.py`, release 2026.12.3,
    // gives.
    let white = [
        "supported_color_modes",
        "color_mode",
        "brightness",
        "color_temp_kelvin",
        "min_color_temp_kelvin",
        "max_color_temp_kelvin",
        "rgb_color",
    ];
    assert_eq!(
        shown("light.whites", &white),
        json!([
            ["color_temp"],
            "color_temp",
            255,
            2700,
            2200,
            6000,
            [255, 167, 87]
        ])
    );
    let color = [
        "supported_color_modes",
        "color_mode",
        "brightness",
        "hs_color",
        "rgb_color",
    ];
    assert_eq!(
        shown("light.colors", &color),
        json!([["rgb"], "rgb", 128, [23.529, 100.0], [255, 100, 0]])
    );
    let both = [
        "supported_color_modes",
        "color_mode",
        "rgbw_color",
        "rgb_color",
        "xy_color",
    ];
    assert_eq!(
        shown("light.both", &both),
        json!([
            ["rgbw"],
            "rgbw",
            [200, 0, 40, 100],
            [200, 67, 93],
            [0.563, 0.284]
        ])
    );
    shelf.changes("rgb:0", json!({"output": false}));
    hub.until_it_is("light.colors", "off").await?;
    assert_eq!(
        shown("light.colors", &color),
        json!([["rgb"], null, null, null, null])
    );
    hub.stop().await
}

#[tokio::test]
async fn a_colour_goes_out_in_the_form_the_lamp_knows() -> TestResult {
    let shelf = Modern::plug_in(colorful()).await?;
    let hub = Hub::with(vec![shelf.told()?])?;
    hub.until_it_is("light.whites", "on").await?;
    let on = "light.turn_on";
    let warm = json!({"color_temp_kelvin": 3000, "transition": 0.1});
    hub.call(on, "light.whites", warm).await?;
    assert_eq!(
        shelf.asked_for("CCT.Set"),
        [json!({"id": 0, "on": true, "ct": 3000, "transition_duration": 0.5})]
    );
    hub.until_it_has("light.whites", "color_temp_kelvin", json!(3000))
        .await?;
    // It has nothing to be blue with, and shines as before.
    hub.call(
        on,
        "light.colors",
        json!({"rgb_color": [0, 0, 255], "brightness_pct": 100}),
    )
    .await?;
    assert_eq!(
        shelf.asked_for("RGB.Set"),
        [json!({"id": 0, "on": true, "brightness": 100, "rgb": [0, 0, 255]})]
    );
    hub.until_it_has("light.colors", "rgb_color", json!([0, 0, 255]))
        .await?;
    hub.call(on, "light.both", json!({"rgbw_color": [1, 2, 3, 4]}))
        .await?;
    hub.call("light.turn_off", "light.both", json!({"transition": 3}))
        .await?;
    assert_eq!(
        shelf.asked_for("RGBW.Set"),
        [
            json!({"id": 0, "on": true, "rgb": [1, 2, 3], "white": 4}),
            json!({"id": 0, "on": false, "transition_duration": 3.0}),
        ]
    );
    hub.until_it_is("light.both", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_lamp_of_two_kinds_is_told_which_one_to_be() -> TestResult {
    let model = Model::new("shellyduobulbg3", "S3BL-C010007AEU", "00005E005323")
        .called("Lamp")
        .having(
            "rgbcct:0",
            json!({"name": null}),
            json!({"output": true, "brightness": 60.0, "mode": "cct", "ct": 4000, "rgb": [255, 0, 0]}),
        );
    let lamp = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![lamp.told()?])?;
    hub.until_it_has("light.lamp", "color_mode", json!("color_temp"))
        .await?;
    assert_eq!(
        hub.attribute("light.lamp", "supported_color_modes"),
        json!(["color_temp", "rgb"])
    );
    hub.call(
        "light.turn_on",
        "light.lamp",
        json!({"rgb_color": [0, 255, 0]}),
    )
    .await?;
    hub.until_it_has("light.lamp", "color_mode", json!("rgb"))
        .await?;
    hub.call(
        "light.turn_on",
        "light.lamp",
        json!({"color_temp_kelvin": 2700}),
    )
    .await?;
    hub.until_it_has("light.lamp", "color_temp_kelvin", json!(2700))
        .await?;
    assert_eq!(
        lamp.asked_for("RGBCCT.Set"),
        [
            json!({"id": 0, "on": true, "rgb": [0, 255, 0], "mode": "rgb"}),
            json!({"id": 0, "on": true, "ct": 2700, "mode": "cct"}),
        ]
    );
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! Lights: every color mode a device can have, and what a light is told.

use crate::node::Setup;
use crate::support::{Hub, Scratch, TestError, TestResult, at};
use cave_home_esphome::messages::*;
use serde_json::{Value, json};

const LAMP: &str = "light.lamp";

fn setup(modes: &[i32]) -> Setup {
    let lamp = ListEntitiesLightResponse {
        key: 1,
        object_id: "lamp".into(),
        supported_color_modes: modes.to_vec(),
        min_mireds: 153.0,
        max_mireds: 500.0,
        ..ListEntitiesLightResponse::default()
    };
    Setup::new("lamp", "Lamp", "00:00:5E:00:53:23").with(&lamp)
}

/// A light that is on in the mode `color_mode`, with a value everywhere.
fn on(color_mode: i32) -> LightStateResponse {
    LightStateResponse {
        key: 1,
        state: true,
        brightness: 0.5,
        color_mode,
        color_brightness: 0.8,
        red: 1.0,
        green: 0.5,
        blue: 0.0,
        white: 0.6,
        color_temperature: 250.0,
        cold_white: 0.2,
        warm_white: 0.4,
        ..LightStateResponse::default()
    }
}

/// The attributes of a light with these `modes` that is `on`.
async fn shown(modes: &[i32], on: &LightStateResponse) -> Result<Value, TestError> {
    let scratch = Scratch::new()?;
    let node = setup(modes).being(on).plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(LAMP, "on").await?;
    let attributes = hub.attributes(LAMP);
    hub.stop().await?;
    Ok(attributes)
}

#[tokio::test]
async fn a_light_that_only_goes_on_and_off() -> TestResult {
    let expected = json!({
        "supported_color_modes": ["onoff"], "color_mode": "onoff", "supported_features": 8,
    });
    assert_eq!(shown(&[1], &on(1)).await?, expected);
    Ok(())
}

#[tokio::test]
async fn a_light_that_can_be_dimmed() -> TestResult {
    let expected = json!({
        "supported_color_modes": ["brightness"], "color_mode": "brightness",
        "brightness": 128, "supported_features": 40,
    });
    // Software of some years ago has a number of its own for that.
    for mode in [2, 3] {
        assert_eq!(shown(&[mode], &on(mode)).await?, expected, "{mode}");
    }
    // One that can also be told to go on without a brightness.
    assert_eq!(shown(&[1, 3], &on(3)).await?, expected);
    Ok(())
}

#[tokio::test]
async fn a_white_light_with_a_temperature() -> TestResult {
    let expected = json!({
        "supported_color_modes": ["color_temp"], "color_mode": "color_temp",
        "brightness": 128, "color_temp_kelvin": 4000,
        "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6536,
        "hs_color": null, "rgb_color": null, "supported_features": 40,
    });
    // One white with a temperature, or a cold and a warm one.
    for mode in [11, 19] {
        assert_eq!(shown(&[mode], &on(mode)).await?, expected, "{mode}");
    }
    Ok(())
}

#[tokio::test]
async fn a_light_with_colors() -> TestResult {
    let rgb = json!({
        "supported_color_modes": ["rgb"], "color_mode": "rgb", "brightness": 128,
        "rgb_color": [204, 102, 0], "hs_color": [30.0, 100.0], "supported_features": 40,
    });
    assert_eq!(shown(&[35], &on(35)).await?, rgb);
    let rgbw = json!({
        "supported_color_modes": ["rgbw"], "color_mode": "rgbw", "brightness": 128,
        "rgbw_color": [204, 102, 0, 153], "rgb_color": null, "hs_color": null,
        "supported_features": 40,
    });
    assert_eq!(shown(&[39], &on(39)).await?, rgbw);
    let mut rgbww = json!({
        "supported_color_modes": ["rgbww"], "color_mode": "rgbww", "brightness": 128,
        "rgbww_color": [204, 102, 0, 51, 102], "rgb_color": null, "hs_color": null,
        "supported_features": 40,
    });
    assert_eq!(shown(&[51], &on(51)).await?, rgbww);
    // It has one white of 250 mireds, which is between 153 and 500: 97 of the
    // way to the warm end and 250 to the cold one.
    rgbww["rgbww_color"] = json!([204, 102, 0, 153, 59]);
    assert_eq!(shown(&[47], &on(47)).await?, rgbww);
    Ok(())
}

/// Many lights show either a color or a white.
#[tokio::test]
async fn a_light_with_several_modes_shows_one() -> TestResult {
    let modes = [35, 11, 7, 3, 1];
    let mut expected = json!({
        "supported_color_modes": ["color_temp", "rgb", "white"], "color_mode": "rgb",
        "brightness": 128, "rgb_color": [204, 102, 0], "hs_color": [30.0, 100.0],
        "color_temp_kelvin": null, "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6536,
        "supported_features": 40,
    });
    assert_eq!(shown(&modes, &on(35)).await?, expected);
    expected["rgb_color"] = Value::Null;
    expected["hs_color"] = Value::Null;
    expected["color_mode"] = json!("white");
    assert_eq!(shown(&modes, &on(7)).await?, expected);
    expected["color_mode"] = json!("color_temp");
    expected["color_temp_kelvin"] = json!(4000);
    assert_eq!(shown(&modes, &on(11)).await?, expected);
    Ok(())
}

#[tokio::test]
async fn a_light_that_is_off_shows_nothing_of_it() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = setup(&[35]);
    let lamp = ListEntitiesLightResponse {
        key: 1,
        object_id: "lamp".into(),
        supported_color_modes: vec![35],
        effects: vec!["None".into(), "Candle".into()],
        ..ListEntitiesLightResponse::default()
    };
    setup.things = vec![lamp.body()];
    let lit = LightStateResponse {
        effect: "Candle".into(),
        ..on(35)
    };
    let node = setup.being(&lit).plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(LAMP, "on").await?;
    assert_eq!(hub.attributes(LAMP)["effect"], json!("Candle"));
    node.says(&LightStateResponse {
        state: false,
        ..lit
    });
    hub.until_it_is(LAMP, "off").await?;
    let expected = json!({
        "supported_color_modes": ["rgb"], "color_mode": null, "brightness": null,
        "rgb_color": null, "hs_color": null, "effect": null,
        "effect_list": ["None", "Candle"], "supported_features": 44,
    });
    assert_eq!(hub.attributes(LAMP), expected);
    hub.stop().await
}

#[tokio::test]
async fn a_light_is_switched_and_dimmed_by_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let off = LightStateResponse {
        state: false,
        ..on(47)
    };
    let mut node = setup(&[47, 11, 35]).being(&off).plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(LAMP, "off").await?;
    // It stays in the mode it has.
    hub.call("light.turn_on", LAMP, json!({ "brightness": 51 }))
        .await?;
    let expected = LightCommandRequest {
        key: 1,
        has_state: true,
        state: true,
        has_brightness: true,
        brightness: 0.2,
        has_color_mode: true,
        color_mode: 47,
        ..LightCommandRequest::default()
    };
    assert_eq!(node.is_told::<LightCommandRequest>().await?, expected);
    hub.until_it_is(LAMP, "on").await?;
    assert_eq!(hub.attributes(LAMP)["brightness"], json!(51));
    hub.call("light.toggle", LAMP, json!({})).await?;
    let expected = LightCommandRequest {
        key: 1,
        has_state: true,
        ..Default::default()
    };
    assert_eq!(node.is_told::<LightCommandRequest>().await?, expected);
    hub.until_it_is(LAMP, "off").await?;
    hub.stop().await
}

/// Nothing is known about how it is, so it takes its simplest mode.
#[tokio::test]
async fn a_light_that_has_said_nothing_can_be_switched_on() -> TestResult {
    let scratch = Scratch::new()?;
    for (modes, brightness, mode) in [
        (&[47, 11, 35][..], Some(1.0 / 255.0), Some(11)),
        (&[1, 3], Some(1.0 / 255.0), Some(3)),
        // It cannot be dimmed.
        (&[1], None, Some(1)),
        (&[], None, None),
    ] {
        let mut node = setup(modes).plug_in().await?;
        let hub = Hub::start(&scratch, vec![at(&node)])?;
        hub.until_it_is(LAMP, "unknown").await?;
        node.is_heard().await?;
        hub.call("light.turn_on", LAMP, json!({ "brightness": 1 }))
            .await?;
        let expected = LightCommandRequest {
            key: 1,
            has_state: true,
            state: true,
            has_brightness: brightness.is_some(),
            brightness: brightness.unwrap_or_default(),
            has_color_mode: mode.is_some(),
            color_mode: mode.unwrap_or_default(),
            ..LightCommandRequest::default()
        };
        assert_eq!(
            node.is_told::<LightCommandRequest>().await?,
            expected,
            "{modes:?}"
        );
        hub.stop().await?;
    }
    Ok(())
}

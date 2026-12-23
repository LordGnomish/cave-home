// SPDX-License-Identifier: Apache-2.0
//! Lights (`components/esphome/light.py`, `components/light/__init__.py`).
//!
//! A light says which color modes it has and which one it shows. A mode is a
//! set of abilities, a bit for each, and this finds the mode of Home Assistant
//! that fits best.
//!
//! The attributes are what the light has said. The color of a white and the
//! color of a color with white in it, which Home Assistant works out from the
//! others (`hs_color` and `rgb_color` of such a light, `xy_color` of all), are
//! not here.

use super::numbers::{meant, round_to, whole};
use super::{Message, on_off, set};
use crate::adapter::line::Refusal;
use crate::adapter::wish::Wish;
use crate::messages::{
    LightCommandRequest, LightStateResponse, ListEntitiesLightResponse, Numbered,
};
use cave_home_hub::Attributes;
use serde_json::{Value, json};

/// The abilities (`LightColorCapability` in `model.py`).
const ON_OFF: i32 = 1;
const BRIGHTNESS: i32 = 1 << 1;
const WHITE: i32 = 1 << 2;
const COLOR_TEMPERATURE: i32 = 1 << 3;
const COLD_WARM_WHITE: i32 = 1 << 4;
const RGB: i32 = 1 << 5;

const DIMMABLE: i32 = ON_OFF | BRIGHTNESS;

/// The modes of Home Assistant, with the abilities of the light that make one
/// (`_COLOR_MODE_MAPPING`).
const MODES: [(&str, i32); 10] = [
    ("onoff", ON_OFF),
    ("brightness", DIMMABLE),
    ("brightness", BRIGHTNESS),
    ("color_temp", DIMMABLE | COLOR_TEMPERATURE),
    ("color_temp", DIMMABLE | COLD_WARM_WHITE),
    ("rgb", DIMMABLE | RGB),
    ("rgbw", DIMMABLE | RGB | WHITE),
    ("rgbww", DIMMABLE | RGB | WHITE | COLOR_TEMPERATURE),
    ("rgbww", DIMMABLE | RGB | COLD_WARM_WHITE),
    ("white", DIMMABLE | WHITE),
];

/// `LightEntityFeature`
const EFFECT: u8 = 4;
const FLASH: u8 = 8;
const TRANSITION: u8 = 32;

const fn has(mode: i32, abilities: i32) -> bool {
    mode & abilities == abilities
}

/// The mode of Home Assistant for `mode`: the one that is the same, or the one
/// with the most of its abilities.
fn mode_name(mode: i32) -> Option<&'static str> {
    let same = MODES.iter().find(|(_, abilities)| *abilities == mode);
    let fitting = MODES.iter().filter(|(_, abilities)| has(mode, *abilities));
    same.or_else(|| fitting.max_by_key(|(_, abilities)| abilities.count_ones()))
        .map(|(name, _)| *name)
}

/// The modes the light has, in the order of the alphabet. A light that can
/// more than go on and off is not listed with the simpler modes.
fn modes(listed: &ListEntitiesLightResponse) -> Vec<&'static str> {
    let modes = listed.supported_color_modes.iter();
    let mut names: Vec<_> = modes.filter_map(|mode| mode_name(*mode)).collect();
    names.sort_unstable();
    names.dedup();
    for simple in ["onoff", "brightness"] {
        if names.len() > 1 {
            names.retain(|name| *name != simple);
        }
    }
    if names.is_empty() || names == ["white"] {
        names = vec!["onoff"];
    }
    names
}

/// The temperature in Kelvin for one in mireds.
fn kelvin(mireds: f32) -> i32 {
    let mireds = meant(mireds);
    whole(if mireds > 0.0 {
        1_000_000.0 / mireds
    } else {
        mireds
    })
}

/// From 0 to 255.
fn of_255(part: f64) -> i32 {
    whole(part * 255.0)
}

pub fn shown(
    listed: &ListEntitiesLightResponse,
    state: Option<&LightStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let modes = modes(listed);
    let can = |wanted: &[&str]| modes.iter().any(|mode| wanted.contains(mode));
    let native = &listed.supported_color_modes;
    let has_effects = !listed.effects.is_empty();
    let mut features = FLASH;
    if native.iter().any(|mode| !matches!(mode, 0 | &ON_OFF)) {
        features |= TRANSITION;
    }
    if has_effects {
        features |= EFFECT;
        set(attributes, "effect_list", json!(listed.effects));
    }
    set(attributes, "supported_features", json!(features));
    set(attributes, "supported_color_modes", json!(modes));

    let on = state.filter(|is| is.state);
    let mode = on.and_then(|is| mode_name(is.color_mode));
    set(attributes, "color_mode", json!(mode));
    if has_effects {
        set(attributes, "effect", json!(on.map(|is| &is.effect)));
    }
    if modes != ["onoff"] {
        let brightness = on.filter(|_| mode.is_some_and(|mode| mode != "onoff"));
        let brightness = brightness.map(|is| of_255(meant(is.brightness)));
        set(attributes, "brightness", json!(brightness));
    }
    if can(&["color_temp"]) {
        // The warmest light is the one with the most mireds.
        set(
            attributes,
            "min_color_temp_kelvin",
            json!(kelvin(listed.max_mireds)),
        );
        set(
            attributes,
            "max_color_temp_kelvin",
            json!(kelvin(listed.min_mireds)),
        );
        let temperature = on.filter(|_| mode == Some("color_temp"));
        let temperature = temperature.map(|is| kelvin(is.color_temperature));
        set(attributes, "color_temp_kelvin", json!(temperature));
    }
    if can(&["rgb", "rgbw", "rgbww", "color_temp"]) {
        let rgb = on.filter(|_| mode == Some("rgb")).map(rgb);
        set(attributes, "rgb_color", json!(rgb));
        set(attributes, "hs_color", json!(rgb.map(hue_and_saturation)));
    }
    if can(&["rgbw"]) {
        let color = on.filter(|_| mode == Some("rgbw"));
        let color = color.map(|is| {
            let [red, green, blue] = rgb(is);
            [red, green, blue, of_255(meant(is.white))]
        });
        set(attributes, "rgbw_color", json!(color));
    }
    if can(&["rgbww"]) {
        let color = on.filter(|_| mode == Some("rgbww"));
        let color: Option<Value> = color.map(|is| {
            let [red, green, blue] = rgb(is);
            let [cold, warm] = whites(listed, is);
            json!([red, green, blue, cold, warm])
        });
        set(attributes, "rgbww_color", json!(color));
    }
    Some(on_off(state?.state))
}

fn rgb(state: &LightStateResponse) -> [i32; 3] {
    let strength = meant(state.color_brightness);
    [state.red, state.green, state.blue].map(|part| of_255(meant(part) * strength))
}

/// How strong the cold and the warm white are. A light that has one white with
/// a temperature is taken for one that mixes the two.
fn whites(listed: &ListEntitiesLightResponse, state: &LightStateResponse) -> [i32; 2] {
    let mut native = listed.supported_color_modes.iter();
    if native.any(|mode| has(*mode, COLD_WARM_WHITE)) {
        return [state.cold_white, state.warm_white].map(|part| of_255(meant(part)));
    }
    let (coldest, warmest) = (meant(listed.min_mireds), meant(listed.max_mireds));
    let white = meant(state.white);
    if warmest <= coldest {
        return [of_255(white); 2];
    }
    let temperature = meant(state.color_temperature).max(coldest).min(warmest);
    let warm = (temperature - coldest) / (warmest - coldest);
    let cold = 1.0 - warm;
    let strongest = cold.max(warm);
    [cold, warm].map(|part| of_255(white * (part / strongest)))
}

/// The hue from 0 to 360 and the saturation from 0 to 100
/// (`color_RGB_to_hs`, `util/color.py`).
fn hue_and_saturation(rgb: [i32; 3]) -> [f64; 2] {
    let [red, green, blue] = rgb;
    let strongest = red.max(green).max(blue);
    let range = f64::from(strongest - red.min(green).min(blue));
    if range == 0.0 {
        return [0.0, 0.0];
    }
    let far = |part: i32| f64::from(strongest - part) / range;
    let sixth = if red == strongest {
        far(blue) - far(green)
    } else if green == strongest {
        2.0 + far(red) - far(blue)
    } else {
        4.0 + far(green) - far(red)
    };
    let hue = (sixth / 6.0).rem_euclid(1.0);
    [
        round_to(hue * 360.0, 3),
        round_to(range / f64::from(strongest) * 100.0, 3),
    ]
}

pub fn message(
    listed: &ListEntitiesLightResponse,
    state: Option<&LightStateResponse>,
    wish: &Wish,
) -> Result<Message, Refusal> {
    let brightness = match wish {
        Wish::TurnOn { brightness } => *brightness,
        Wish::Toggle if state.is_none_or(|is| !is.state) => None,
        Wish::TurnOff | Wish::Toggle => {
            let command = LightCommandRequest {
                key: listed.key,
                has_state: true,
                device_id: listed.device_id,
                ..LightCommandRequest::default()
            };
            return Ok(command.body());
        }
        _ => return Err(Refusal::NotSupported),
    };
    // What cannot be dimmed takes no notice of the brightness.
    let brightness = brightness.filter(|_| modes(listed) != ["onoff"]);
    let needed = if brightness.is_some() { BRIGHTNESS } else { 0 };
    let native = listed.supported_color_modes.iter().copied();
    let fitting: Vec<i32> = native.filter(|mode| has(*mode, needed)).collect();
    // The light stays in its color mode if it can, and else takes the simplest
    // one there is.
    let current = state.map(|is| is.color_mode);
    let mode = current
        .filter(|mode| fitting.contains(mode))
        .or_else(|| fitting.iter().copied().min_by_key(|mode| mode.count_ones()));
    let part = brightness.map(|brightness| f64::from(brightness.get()) / 255.0);
    let command = LightCommandRequest {
        key: listed.key,
        has_state: true,
        state: true,
        has_brightness: part.is_some(),
        brightness: part.unwrap_or_default() as f32,
        has_color_mode: mode.is_some(),
        color_mode: mode.unwrap_or_default(),
        device_id: listed.device_id,
        ..LightCommandRequest::default()
    };
    Ok(command.body())
}

#[cfg(test)]
mod tests {
    use super::{
        COLOR_TEMPERATURE, DIMMABLE, ON_OFF, RGB, WHITE, hue_and_saturation, mode_name, whites,
    };
    use crate::messages::{LightStateResponse, ListEntitiesLightResponse};
    use serde_json::json;

    /// The numbers are those of `colorsys` in Python, rounded as Home
    /// Assistant does it.
    #[test]
    fn a_color_has_a_hue() {
        for (rgb, expected) in [
            ([255, 0, 0], json!([0.0, 100.0])),
            ([0, 255, 0], json!([120.0, 100.0])),
            ([0, 0, 255], json!([240.0, 100.0])),
            ([255, 128, 0], json!([30.118, 100.0])),
            ([255, 0, 128], json!([329.882, 100.0])),
            ([10, 20, 30], json!([210.0, 66.667])),
            ([77, 13, 201], json!([260.426, 93.532])),
            ([64, 64, 64], json!([0.0, 0.0])),
            ([0, 0, 0], json!([0.0, 0.0])),
        ] {
            assert_eq!(json!(hue_and_saturation(rgb)), expected, "{rgb:?}");
        }
    }

    /// The white of a light with one white and a temperature, also of one that
    /// says a temperature it does not have.
    #[test]
    fn one_white_is_taken_for_two() {
        let mut listed = ListEntitiesLightResponse {
            min_mireds: 100.0,
            max_mireds: 500.0,
            ..ListEntitiesLightResponse::default()
        };
        let white = |color_temperature| LightStateResponse {
            white: 1.0,
            color_temperature,
            ..LightStateResponse::default()
        };
        for (temperature, expected) in [
            (100.0, [255, 0]),
            (200.0, [255, 85]),
            (300.0, [255, 255]),
            (500.0, [0, 255]),
            (50.0, [255, 0]),
            (900.0, [0, 255]),
        ] {
            assert_eq!(
                whites(&listed, &white(temperature)),
                expected,
                "{temperature}"
            );
        }
        listed.min_mireds = 500.0;
        assert_eq!(whites(&listed, &white(500.0)), [255, 255]);
    }

    /// A mode that nobody knows yet is the known one with the most of its
    /// abilities.
    #[test]
    fn a_new_mode_is_like_an_old_one() {
        const NEW: i32 = 1 << 9;
        for (mode, expected) in [
            (0, None),
            (ON_OFF | NEW, Some("onoff")),
            (DIMMABLE | NEW, Some("brightness")),
            (DIMMABLE | RGB | COLOR_TEMPERATURE, Some("rgb")),
            (DIMMABLE | RGB | WHITE | NEW, Some("rgbw")),
            (DIMMABLE | WHITE | COLOR_TEMPERATURE, Some("white")),
        ] {
            assert_eq!(mode_name(mode), expected, "{mode}");
        }
    }
}

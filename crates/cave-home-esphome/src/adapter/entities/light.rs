// SPDX-License-Identifier: Apache-2.0
//! Lights (`components/esphome/light.py`, `components/light/__init__.py`).
//!
//! A light says which color modes it has and which one it shows. A mode is a
//! set of abilities, a bit for each, and this finds the mode of Home Assistant
//! that fits best.
//!
//! The home asks for a color in one of the modes this light has reported, and
//! the light is told the mode of its own with the fewest abilities that has it.

use super::numbers::{meant, whole};
use super::{Message, on_off, set};
use crate::messages::{
    LightCommandRequest, LightStateResponse, ListEntitiesLightResponse, Numbered,
};
use cave_home_hub::Attributes;
use cave_home_hub::color::{self, Whites};
use cave_home_hub::command::{Color, Flash, TurnOff, TurnOn};
use cave_home_hub::feature::light::{EFFECT, FLASH, TRANSITION};
use serde_json::json;
use std::time::Duration;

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
fn of_255(part: f64) -> u8 {
    u8::try_from(whole(part * 255.0).clamp(0, 255)).unwrap_or_default()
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
    let ends = [listed.max_mireds, listed.min_mireds].map(kelvin);
    // The home needs them for a light with two whites as well, to ask it for a
    // temperature. Home Assistant asks the light itself.
    if can(&["color_temp", "rgbww"]) {
        // The warmest light is the one with the most mireds.
        set(attributes, "min_color_temp_kelvin", json!(ends[0]));
        set(attributes, "max_color_temp_kelvin", json!(ends[1]));
    }
    let temperature = on.filter(|_| mode == Some("color_temp"));
    let temperature = temperature.map(|is| kelvin(is.color_temperature));
    if can(&["color_temp"]) {
        set(attributes, "color_temp_kelvin", json!(temperature));
    }
    if !can(&["rgb", "rgbw", "rgbww", "color_temp"]) {
        return Some(on_off(state?.state));
    }
    // What the light has said, and the color that a person sees then.
    let (mut rgbw, mut rgbww, mut seen) = (None, None, None);
    match (mode, on) {
        (Some("rgb"), Some(is)) => seen = Some(rgb(is)),
        (Some("rgbw"), Some(is)) => {
            let ((red, green, blue), white) = (rgb(is), of_255(meant(is.white)));
            rgbw = Some([red, green, blue, white]);
            seen = Some(color::rgbw_to_rgb(red, green, blue, white));
        }
        (Some("rgbww"), Some(is)) => {
            let ((red, green, blue), [cold, warm]) = (rgb(is), whites(listed, is));
            let [warmest, coldest] = ends.map(|end| u32::try_from(end).unwrap_or_default());
            let whites = Whites { warmest, coldest };
            rgbww = Some([red, green, blue, cold, warm]);
            seen = Some(color::rgbww_to_rgb(red, green, blue, cold, warm, whites));
        }
        _ => {}
    }
    let kelvin = temperature.and_then(|kelvin| u32::try_from(kelvin).ok());
    let shown = if let Some((red, green, blue)) = seen {
        let hs = color::rgb_to_hs(red, green, blue);
        Some((hs, (red, green, blue), color::rgb_to_xy(red, green, blue)))
    } else {
        kelvin.filter(|kelvin| *kelvin > 0).map(|kelvin| {
            let (hue, saturation) = color::kelvin_to_hs(kelvin);
            let rgb = color::hs_to_rgb(hue, saturation);
            ((hue, saturation), rgb, color::hs_to_xy(hue, saturation))
        })
    };
    set(attributes, "hs_color", json!(shown.map(|(hs, ..)| hs)));
    set(attributes, "rgb_color", json!(shown.map(|(_, rgb, _)| rgb)));
    set(attributes, "xy_color", json!(shown.map(|(.., xy)| xy)));
    if can(&["rgbw"]) {
        set(attributes, "rgbw_color", json!(rgbw));
    }
    if can(&["rgbww"]) {
        set(attributes, "rgbww_color", json!(rgbww));
    }
    Some(on_off(state?.state))
}

fn rgb(state: &LightStateResponse) -> (u8, u8, u8) {
    let strength = meant(state.color_brightness);
    let part = |part| of_255(meant(part) * strength);
    (part(state.red), part(state.green), part(state.blue))
}

/// How strong the cold and the warm white are. A light that has one white with
/// a temperature is taken for one that mixes the two.
fn whites(listed: &ListEntitiesLightResponse, state: &LightStateResponse) -> [u8; 2] {
    if has_both_whites(listed) {
        return [state.cold_white, state.warm_white].map(|part| of_255(meant(part)));
    }
    let white = meant(state.white);
    cold_and_warm(listed, meant(state.color_temperature)).map(|part| of_255(white * part))
}

fn has_both_whites(listed: &ListEntitiesLightResponse) -> bool {
    let mut native = listed.supported_color_modes.iter();
    native.any(|mode| has(*mode, COLD_WARM_WHITE))
}

/// How much of the cold and of the warm white make a white of so many mireds,
/// the stronger one at its full strength.
fn cold_and_warm(listed: &ListEntitiesLightResponse, mireds: f64) -> [f64; 2] {
    let (coldest, warmest) = (meant(listed.min_mireds), meant(listed.max_mireds));
    if warmest <= coldest {
        return [1.0; 2];
    }
    let warm = (mireds.max(coldest).min(warmest) - coldest) / (warmest - coldest);
    let cold = 1.0 - warm;
    let strongest = cold.max(warm);
    [cold / strongest, warm / strongest]
}

/// The message for a light that goes on.
pub fn on(
    listed: &ListEntitiesLightResponse,
    state: Option<&LightStateResponse>,
    on: &TurnOn,
) -> Message {
    message(listed, turned_on(listed, state, on))
}

/// The message for a light that goes off.
pub fn off(listed: &ListEntitiesLightResponse, off: TurnOff) -> Message {
    message(listed, turned_off(off))
}

fn message(listed: &ListEntitiesLightResponse, command: LightCommandRequest) -> Message {
    let command = LightCommandRequest {
        key: listed.key,
        has_state: true,
        device_id: listed.device_id,
        ..command
    };
    command.body()
}

/// `EsphomeLight.async_turn_off`. A light knows no other way of going off.
fn turned_off(off: TurnOff) -> LightCommandRequest {
    LightCommandRequest {
        has_transition_length: off.transition.is_some(),
        transition_length: off.transition.map_or(0, milliseconds),
        has_flash_length: off.flash.is_some(),
        flash_length: off.flash.map_or(0, length),
        ..LightCommandRequest::default()
    }
}

/// `EsphomeLight.async_turn_on`
fn turned_on(
    listed: &ListEntitiesLightResponse,
    state: Option<&LightStateResponse>,
    on: &TurnOn,
) -> LightCommandRequest {
    let timing = TurnOff {
        transition: on.transition,
        flash: on.flash,
    };
    let mut command = LightCommandRequest {
        state: true,
        has_brightness: on.brightness.is_some(),
        brightness: on.brightness.map_or(0.0, |level| part(level.get())) as f32,
        has_effect: on.effect.is_some(),
        effect: on.effect.clone().unwrap_or_default(),
        ..turned_off(timing)
    };
    let needed = if command.has_brightness {
        BRIGHTNESS
    } else {
        0
    };
    let mut fitting = with(&listed.supported_color_modes, needed);
    if let Some(color) = on.color {
        fitting = with(&fitting, paint(&mut command, listed, &fitting, color));
    }
    // The light stays in its color mode if no color is asked for and it can,
    // and else takes the simplest one there is.
    let current = state.map(|is| is.color_mode);
    let mode = current
        .filter(|mode| on.color.is_none() && fitting.contains(mode))
        .or_else(|| fitting.iter().copied().min_by_key(|mode| mode.count_ones()));
    command.has_color_mode = mode.is_some();
    command.color_mode = mode.unwrap_or_default();
    command
}

/// Those of `modes` that have all of `abilities`.
fn with(modes: &[i32], abilities: i32) -> Vec<i32> {
    let modes = modes.iter().copied();
    modes.filter(|mode| has(*mode, abilities)).collect()
}

/// Put `color` into `command`. Returns the abilities a mode needs for it.
fn paint(
    command: &mut LightCommandRequest,
    listed: &ListEntitiesLightResponse,
    modes: &[i32],
    color: Color,
) -> i32 {
    match color {
        Color::Rgb(red, green, blue) => {
            colored(command, [red, green, blue]);
            RGB
        }
        Color::Rgbw(red, green, blue, white) => {
            colored(command, [red, green, blue]);
            command.has_white = true;
            command.white = part(white) as f32;
            RGB | WHITE
        }
        Color::Rgbww(red, green, blue, cold, warm) => {
            colored(command, [red, green, blue]);
            if !with(modes, RGB | COLD_WARM_WHITE).is_empty() {
                set_whites(command, [part(cold), part(warm)]);
                return RGB | COLD_WARM_WHITE;
            }
            // It has one white with a temperature.
            command.has_white = true;
            command.white = part(cold.max(warm)) as f32;
            if cold.max(warm) != 0 {
                let of_warm = part(warm) / (part(cold) + part(warm));
                let (coldest, warmest) = (meant(listed.min_mireds), meant(listed.max_mireds));
                command.has_color_temperature = true;
                let more = of_warm * (warmest - coldest);
                command.color_temperature = (coldest + more) as f32;
            }
            RGB | COLOR_TEMPERATURE | WHITE
        }
        Color::Kelvin(kelvin) => {
            let mireds = 1_000_000.0 / f64::from(kelvin.max(1));
            command.has_color_temperature = true;
            command.color_temperature = mireds as f32;
            if !with(modes, COLOR_TEMPERATURE).is_empty() {
                return COLOR_TEMPERATURE;
            }
            // Without the two whites the light would count the brightness
            // twice.
            set_whites(command, cold_and_warm(listed, mireds));
            COLD_WARM_WHITE
        }
        // The brightness is that of the white.
        Color::White => {
            command.has_white = true;
            command.white = 1.0;
            BRIGHTNESS | WHITE
        }
        // No light of this family has said that it knows these.
        Color::Hs(hue, saturation) => {
            let (red, green, blue) = color::hs_to_rgb(hue, saturation);
            paint(command, listed, modes, Color::Rgb(red, green, blue))
        }
        Color::Xy(x, y) => {
            let (red, green, blue) = color::xy_to_rgb(x, y);
            paint(command, listed, modes, Color::Rgb(red, green, blue))
        }
    }
}

/// The color at its full strength, and how strong it is.
fn colored(command: &mut LightCommandRequest, rgb: [u8; 3]) {
    let rgb = rgb.map(part);
    let strongest = rgb.into_iter().fold(0.0, f64::max);
    let full = if strongest == 0.0 { 1.0 } else { strongest };
    command.has_rgb = true;
    [command.red, command.green, command.blue] = rgb.map(|part| (part / full) as f32);
    command.has_color_brightness = true;
    command.color_brightness = strongest as f32;
}

const fn set_whites(command: &mut LightCommandRequest, [cold, warm]: [f64; 2]) {
    (command.has_cold_white, command.has_warm_white) = (true, true);
    (command.cold_white, command.warm_white) = (cold as f32, warm as f32);
}

fn part(of_255: u8) -> f64 {
    f64::from(of_255) / 255.0
}

fn milliseconds(time: Duration) -> u32 {
    u32::try_from(whole(time.as_secs_f64() * 1000.0)).unwrap_or_default()
}

/// `FLASH_LENGTHS`
const fn length(flash: Flash) -> u32 {
    match flash {
        Flash::Short => 2_000,
        Flash::Long => 10_000,
    }
}

#[cfg(test)]
mod tests {
    use super::{COLOR_TEMPERATURE, DIMMABLE, ON_OFF, RGB, WHITE, mode_name, whites};
    use crate::messages::{LightStateResponse, ListEntitiesLightResponse};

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

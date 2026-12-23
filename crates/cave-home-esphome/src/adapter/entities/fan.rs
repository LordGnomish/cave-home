// SPDX-License-Identifier: Apache-2.0
//! Fans (`components/esphome/fan.py`, `components/fan/__init__.py`).

use super::{Message, on_off, set};
use crate::adapter::line::Refusal;
use crate::adapter::wish::{FanWish, Wish};
use crate::messages::{FanCommandRequest, FanStateResponse, ListEntitiesFanResponse, Numbered};
use cave_home_hub::Attributes;
use serde_json::json;

/// `FanEntityFeature`
const SET_SPEED: u8 = 1;
const OSCILLATE: u8 = 2;
const DIRECTION: u8 = 4;
const PRESET_MODE: u8 = 8;
const TURN_OFF: u8 = 16;
const TURN_ON: u8 = 32;

const DIRECTIONS: [&str; 2] = ["forward", "reverse"];

/// The speeds of a fan that has some.
fn speeds(listed: &ListEntitiesFanResponse) -> Option<i64> {
    let count = i64::from(listed.supported_speed_count);
    (listed.supports_speed && count > 0).then_some(count)
}

/// The speed `level` of `count` in percent.
const fn percent(level: i64, count: i64) -> i64 {
    level * 100 / count
}

/// The speed of `count` for `percentage`: the lowest that is not less.
const fn level(percentage: i64, count: i64) -> i64 {
    (percentage * count + 99) / 100
}

pub fn shown(
    listed: &ListEntitiesFanResponse,
    state: Option<&FanStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let has_presets = !listed.supported_preset_modes.is_empty();
    let mut features = TURN_OFF | TURN_ON;
    if listed.supports_direction {
        features |= DIRECTION;
        let direction = state.and_then(|is| {
            let place = usize::try_from(is.direction).ok()?;
            DIRECTIONS.get(place)
        });
        set(attributes, "direction", json!(direction));
    }
    if listed.supports_oscillation {
        features |= OSCILLATE;
        set(
            attributes,
            "oscillating",
            json!(state.map(|is| is.oscillating)),
        );
    }
    if let Some(count) = speeds(listed) {
        features |= SET_SPEED;
        let percentage = state.map(|is| percent(is.speed_level.into(), count));
        set(attributes, "percentage", json!(percentage));
        set(
            attributes,
            "percentage_step",
            json!(100.0 / f64::from(listed.supported_speed_count)),
        );
    }
    if has_presets {
        features |= PRESET_MODE;
        set(
            attributes,
            "preset_modes",
            json!(listed.supported_preset_modes),
        );
        set(
            attributes,
            "preset_mode",
            json!(state.map(|is| &is.preset_mode)),
        );
    }
    set(attributes, "supported_features", json!(features));
    Some(on_off(state?.state))
}

pub fn message(
    listed: &ListEntitiesFanResponse,
    state: Option<&FanStateResponse>,
    wish: &Wish,
) -> Result<Message, Refusal> {
    let command = match wish {
        Wish::Toggle if state.is_some_and(|is| is.state) => off(),
        Wish::Toggle | Wish::TurnOn { .. } => on(),
        Wish::TurnOff => off(),
        Wish::Fan(wish) => particular(listed, state, wish)?,
        _ => return Err(Refusal::NotSupported),
    };
    let command = FanCommandRequest {
        key: listed.key,
        device_id: listed.device_id,
        ..command
    };
    Ok(command.body())
}

fn off() -> FanCommandRequest {
    FanCommandRequest {
        has_state: true,
        ..FanCommandRequest::default()
    }
}

fn on() -> FanCommandRequest {
    FanCommandRequest {
        has_state: true,
        state: true,
        ..FanCommandRequest::default()
    }
}

fn particular(
    listed: &ListEntitiesFanResponse,
    state: Option<&FanStateResponse>,
    wish: &FanWish,
) -> Result<FanCommandRequest, Refusal> {
    let speed = |percentage: i64| {
        let count = speeds(listed).ok_or(Refusal::NotSupported)?;
        if percentage <= 0 {
            return Ok(off());
        }
        Ok(FanCommandRequest {
            has_speed_level: true,
            speed_level: level(percentage.min(100), count) as i32,
            ..on()
        })
    };
    let preset = |name: &String| {
        let modes = &listed.supported_preset_modes;
        if modes.contains(name) {
            return Ok(FanCommandRequest {
                has_preset_mode: true,
                preset_mode: name.clone(),
                ..FanCommandRequest::default()
            });
        }
        if modes.is_empty() {
            return Err(Refusal::NotSupported);
        }
        let why = format!("`{name}` is none of: {}", modes.join(", "));
        Err(Refusal::Invalid(why))
    };
    let changed = |by: Option<u8>, direction: i64| {
        let count = speeds(listed).ok_or(Refusal::NotSupported)?;
        let now = state.map_or(0, |is| percent(is.speed_level.into(), count));
        speed(by.map_or_else(
            || percent(level(now, count) + direction, count),
            |by| now + direction * i64::from(by),
        ))
    };
    match wish {
        // The mode goes with the switch: Home Assistant 2026.5.2 looks at it
        // and does not pass it on.
        FanWish::TurnOn {
            percentage,
            preset: name,
        } => {
            let mut command = match percentage {
                // What has only one speed takes no notice of it.
                Some(percentage) if speeds(listed).is_some() => speed((*percentage).into())?,
                _ => on(),
            };
            if let Some(name) = name {
                let chosen = preset(name)?;
                command.has_preset_mode = true;
                command.preset_mode = chosen.preset_mode;
            }
            Ok(command)
        }
        FanWish::Percentage(percentage) => speed((*percentage).into()),
        FanWish::Faster(by) => changed(*by, 1),
        FanWish::Slower(by) => changed(*by, -1),
        FanWish::Oscillate(is_wanted) if listed.supports_oscillation => Ok(FanCommandRequest {
            has_oscillating: true,
            oscillating: *is_wanted,
            ..FanCommandRequest::default()
        }),
        FanWish::Direction(name) if listed.supports_direction => {
            let place = DIRECTIONS.iter().position(|direction| direction == name);
            let place = place.ok_or_else(|| {
                let why = format!("`{name}` is none of: {}", DIRECTIONS.join(", "));
                Refusal::Invalid(why)
            })?;
            Ok(FanCommandRequest {
                has_direction: true,
                direction: i32::try_from(place).unwrap_or_default(),
                ..FanCommandRequest::default()
            })
        }
        FanWish::Oscillate(_) | FanWish::Direction(_) => Err(Refusal::NotSupported),
        FanWish::Preset(name) => preset(name),
    }
}

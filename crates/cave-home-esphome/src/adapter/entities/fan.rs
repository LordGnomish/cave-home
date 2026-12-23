// SPDX-License-Identifier: Apache-2.0
//! Fans (`components/esphome/fan.py`, `components/fan/__init__.py`).

use super::{Message, on_off, set};
use crate::messages::{FanCommandRequest, FanStateResponse, ListEntitiesFanResponse, Numbered};
use cave_home_hub::command::{Direction, Fan, Percent};
use cave_home_hub::feature::fan::{
    DIRECTION, OSCILLATE, PRESET_MODE, SET_SPEED, TURN_OFF, TURN_ON,
};
use cave_home_hub::{Attributes, ControlError};
use serde_json::json;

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

pub fn message(listed: &ListEntitiesFanResponse, command: &Fan) -> Result<Message, ControlError> {
    let command = match command {
        // The mode goes with the switch: Home Assistant 2026.5.2 looks at it
        // and does not pass it on.
        Fan::On { speed, preset } => {
            let on = match speed {
                Some(speed) => at(listed, *speed)?,
                None => on(),
            };
            FanCommandRequest {
                has_preset_mode: preset.is_some(),
                preset_mode: preset.clone().unwrap_or_default(),
                ..on
            }
        }
        Fan::Off => FanCommandRequest {
            has_state: true,
            ..FanCommandRequest::default()
        },
        Fan::Speed(speed) => at(listed, *speed)?,
        Fan::Preset(name) => FanCommandRequest {
            has_preset_mode: true,
            preset_mode: name.clone(),
            ..FanCommandRequest::default()
        },
        Fan::Oscillate(oscillating) => FanCommandRequest {
            has_oscillating: true,
            oscillating: *oscillating,
            ..FanCommandRequest::default()
        },
        Fan::Direction(direction) => FanCommandRequest {
            has_direction: true,
            direction: match direction {
                Direction::Forward => 0,
                Direction::Reverse => 1,
            },
            ..FanCommandRequest::default()
        },
    };
    let command = FanCommandRequest {
        key: listed.key,
        device_id: listed.device_id,
        ..command
    };
    Ok(command.body())
}

fn on() -> FanCommandRequest {
    FanCommandRequest {
        has_state: true,
        state: true,
        ..FanCommandRequest::default()
    }
}

/// On, with the level the fan has for `speed`.
fn at(listed: &ListEntitiesFanResponse, speed: Percent) -> Result<FanCommandRequest, ControlError> {
    let count = speeds(listed).ok_or(ControlError::NotSupported)?;
    Ok(FanCommandRequest {
        has_speed_level: true,
        speed_level: level(speed.get().into(), count) as i32,
        ..on()
    })
}

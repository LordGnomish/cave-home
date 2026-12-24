// SPDX-License-Identifier: Apache-2.0
//! Heating and cooling (`components/esphome/climate.py`,
//! `components/climate/__init__.py`).
//!
//! The home counts in degrees Celsius. A device that counts in other degrees is
//! heard and told in those.

use super::degrees::{HOME, from_celsius, to_celsius};
use super::numbers::{finite, meant, round_to, whole};
use super::{Message, set};
use crate::adapter::session::Version;
use crate::messages::{
    ClimateCommandRequest, ClimateStateResponse, ListEntitiesClimateResponse, Numbered,
};
use cave_home_hub::command::{Climate, HvacMode, Temperature};
use cave_home_hub::feature::climate::{
    FAN_MODE, PRESET_MODE, SWING_MODE, TARGET_HUMIDITY as HUMIDITY,
    TARGET_TEMPERATURE as ONE_TARGET, TARGET_TEMPERATURE_RANGE as TARGET_RANGE, TURN_OFF, TURN_ON,
};
use cave_home_hub::{Attributes, ControlError};
use serde_json::{Value, json};

/// The words for the numbers of `api.proto`, in their order.
const MODES: [&str; 7] = [
    "off",
    "heat_cool",
    "cool",
    "heat",
    "fan_only",
    "dry",
    "auto",
];
/// 1 is none.
const ACTIONS: [&str; 8] = [
    "off",
    "",
    "cooling",
    "heating",
    "idle",
    "drying",
    "fan",
    "defrosting",
];
const FAN_MODES: [&str; 10] = [
    "on", "off", "auto", "low", "medium", "high", "middle", "focus", "diffuse", "quiet",
];
const SWING_MODES: [&str; 4] = ["off", "both", "vertical", "horizontal"];
const PRESETS: [&str; 8] = [
    "none", "home", "away", "boost", "comfort", "eco", "sleep", "activity",
];

const OFF: &str = "off";
const COOL: &str = "cool";
const HEAT: &str = "heat";

/// Since this version a device says in one number what it can.
const HAS_FLAGS: Version = Version(1, 13);

/// `ClimateFeature` in `model.py`
const CURRENT_TEMPERATURE: u32 = 1;
const CAN_HAVE_TWO_TARGETS: u32 = 1 << 1;
const HAS_TWO_TARGETS: u32 = 1 << 2;
const CURRENT_HUMIDITY: u32 = 1 << 3;
const TARGET_HUMIDITY: u32 = 1 << 4;
const ACTION: u32 = 1 << 5;

type Listed = ListEntitiesClimateResponse;

fn word<'w>(words: &[&'w str], number: i32) -> Option<&'w str> {
    let word = words.get(usize::try_from(number).ok()?)?;
    Some(*word).filter(|word| !word.is_empty())
}

/// The words for `numbers`, and those the device has made up itself.
fn words<'w>(words: &[&'w str], numbers: &[i32], own: &'w [String]) -> Vec<&'w str> {
    let common = numbers.iter().filter_map(|number| word(words, *number));
    common.chain(own.iter().map(String::as_str)).collect()
}

fn abilities(listed: &Listed, version: Version) -> u32 {
    if version >= HAS_FLAGS {
        return listed.feature_flags;
    }
    [
        (listed.supports_current_temperature, CURRENT_TEMPERATURE),
        (
            listed.supports_two_point_target_temperature,
            HAS_TWO_TARGETS,
        ),
        (listed.supports_current_humidity, CURRENT_HUMIDITY),
        (listed.supports_target_humidity, TARGET_HUMIDITY),
        (listed.supports_action, ACTION),
    ]
    .into_iter()
    .filter(|(can, _)| *can)
    .fold(0, |all, (_, ability)| all | ability)
}

fn features(listed: &Listed, version: Version) -> u32 {
    let abilities = abilities(listed, version);
    let modes = words(&MODES, &listed.supported_modes, &[]);
    let has_no = |numbers: &[i32], own: &[String]| numbers.is_empty() && own.is_empty();
    let targets = if abilities & HAS_TWO_TARGETS != 0 {
        TARGET_RANGE
    } else if abilities & CAN_HAVE_TWO_TARGETS != 0 {
        ONE_TARGET | TARGET_RANGE
    } else {
        ONE_TARGET
    };
    [
        (abilities & TARGET_HUMIDITY != 0, HUMIDITY),
        (
            !has_no(&listed.supported_presets, &listed.supported_custom_presets),
            PRESET_MODE,
        ),
        (
            !has_no(
                &listed.supported_fan_modes,
                &listed.supported_custom_fan_modes,
            ),
            FAN_MODE,
        ),
        (!listed.supported_swing_modes.is_empty(), SWING_MODE),
        (modes.len() > 1 && modes.contains(&OFF), TURN_OFF | TURN_ON),
    ]
    .into_iter()
    .filter(|(can, _)| *can)
    .fold(targets, |all, (_, feature)| all | feature)
}

/// A temperature of the device for the home, in the steps in which the device
/// measures: whole degrees, halves or tenths.
fn temperature(listed: &Listed, value: Option<f64>) -> Value {
    let steps = [
        listed.visual_current_temperature_step,
        listed.visual_target_temperature_step,
    ];
    let step = steps.into_iter().find(|step| *step != 0.0);
    let step = meant(step.unwrap_or_default());
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return Value::Null;
    };
    let value = to_celsius(listed.temperature_unit, value);
    if step >= 1.0 {
        json!(whole(value))
    } else if step >= 0.5 {
        json!((value * 2.0).round_ties_even() / 2.0)
    } else {
        json!(round_to(value, 1))
    }
}

/// The temperatures the device is to reach. One that heats below a temperature
/// and cools above another one says both, and only the one for its mode counts
/// when it does just one of the two.
struct Targets {
    one: Option<f64>,
    low: Option<f64>,
    high: Option<f64>,
}

fn targets(abilities: u32, mode: Option<&str>, state: &ClimateStateResponse) -> Targets {
    let (low, high) = (
        finite(state.target_temperature_low),
        finite(state.target_temperature_high),
    );
    let one = if abilities & (CAN_HAVE_TWO_TARGETS | HAS_TWO_TARGETS) == 0 {
        finite(state.target_temperature)
    } else {
        match mode {
            Some(HEAT) => low,
            Some(COOL) => high,
            _ => None,
        }
    };
    Targets { one, low, high }
}

pub fn shown(
    listed: &Listed,
    version: Version,
    state: Option<&ClimateStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let abilities = abilities(listed, version);
    let features = features(listed, version);
    let can = |feature: u32| features & feature != 0;
    let fan_modes = words(
        &FAN_MODES,
        &listed.supported_fan_modes,
        &listed.supported_custom_fan_modes,
    );
    let presets = words(
        &PRESETS,
        &listed.supported_presets,
        &listed.supported_custom_presets,
    );
    let swing_modes = words(&SWING_MODES, &listed.supported_swing_modes, &[]);
    let mode = state.and_then(|is| word(&MODES, is.mode));
    let targets = state.map(|is| targets(abilities, mode, is));
    let target =
        |one: fn(&Targets) -> Option<f64>| temperature(listed, targets.as_ref().and_then(one));
    let own = |own: &str, common: Option<&str>| match own {
        "" => json!(common),
        own => json!(own),
    };
    let current = state.filter(|_| abilities & CURRENT_TEMPERATURE != 0);
    let current = current.and_then(|is| finite(is.current_temperature));

    let mut all = vec![
        ("supported_features", json!(features)),
        ("temperature_unit", json!(HOME)),
        (
            "hvac_modes",
            json!(words(&MODES, &listed.supported_modes, &[])),
        ),
        (
            "min_temp",
            temperature(listed, finite(listed.visual_min_temperature)),
        ),
        (
            "max_temp",
            temperature(listed, finite(listed.visual_max_temperature)),
        ),
        ("current_temperature", temperature(listed, current)),
    ];
    let step = round_to(meant(listed.visual_target_temperature_step), 1);
    if step != 0.0 {
        all.push(("target_temp_step", json!(step)));
    }
    if can(ONE_TARGET) {
        all.push(("temperature", target(|targets| targets.one)));
    }
    if can(TARGET_RANGE) {
        all.push(("target_temp_high", target(|targets| targets.high)));
        all.push(("target_temp_low", target(|targets| targets.low)));
    }
    if can(HUMIDITY) {
        let humidity = state.and_then(|is| finite(is.target_humidity)).map(whole);
        all.push((
            "min_humidity",
            json!(whole(meant(listed.visual_min_humidity))),
        ));
        all.push((
            "max_humidity",
            json!(whole(meant(listed.visual_max_humidity))),
        ));
        all.push(("humidity", json!(humidity)));
    }
    if can(FAN_MODE) {
        let mode = state.map(|is| own(&is.custom_fan_mode, word(&FAN_MODES, is.fan_mode)));
        all.push(("fan_modes", json!(fan_modes)));
        all.push(("fan_mode", json!(mode)));
    }
    if can(PRESET_MODE) {
        let preset = state.map(|is| own(&is.custom_preset, word(&PRESETS, is.preset)));
        all.push(("preset_modes", json!(presets)));
        all.push(("preset_mode", json!(preset)));
    }
    if can(SWING_MODE) {
        let mode = state.and_then(|is| word(&SWING_MODES, is.swing_mode));
        all.push(("swing_modes", json!(swing_modes)));
        all.push(("swing_mode", json!(mode)));
    }
    if let Some(state) = state {
        let humidity = finite(state.current_humidity).filter(|_| abilities & CURRENT_HUMIDITY != 0);
        if let Some(humidity) = humidity {
            all.push(("current_humidity", json!(whole(humidity))));
        }
        let action = word(&ACTIONS, state.action).filter(|_| abilities & ACTION != 0);
        if let Some(action) = action {
            all.push(("hvac_action", json!(action)));
        }
    }
    for (name, value) in all {
        set(attributes, name, value);
    }
    mode.map(str::to_owned)
}

pub fn message(
    listed: &Listed,
    version: Version,
    state: Option<&ClimateStateResponse>,
    command: &Climate,
) -> Result<Message, ControlError> {
    let command = match command {
        Climate::On(Some(mode)) | Climate::Mode(mode) => to_mode(listed, *mode)?,
        Climate::Off => to_mode(listed, HvacMode::Off)?,
        Climate::Temperature { to, mode } => {
            let command = mode.map(|mode| to_mode(listed, mode)).transpose()?;
            let current = state.and_then(|is| word(&MODES, is.mode));
            let mode = mode.map(HvacMode::word).or(current);
            let has_two = features(listed, version) & TARGET_RANGE != 0;
            let to = for_the_device(listed, *to);
            to_temperature(command.unwrap_or_default(), to, mode, has_two)?
        }
        Climate::Humidity(humidity) => ClimateCommandRequest {
            has_target_humidity: true,
            target_humidity: humidity.get().into(),
            ..ClimateCommandRequest::default()
        },
        Climate::FanMode(name) => {
            let own = &listed.supported_custom_fan_modes;
            let (number, own) = choose(&FAN_MODES, &listed.supported_fan_modes, own, name)?;
            ClimateCommandRequest {
                has_fan_mode: number.is_some(),
                fan_mode: number.unwrap_or_default(),
                has_custom_fan_mode: own.is_some(),
                custom_fan_mode: own.unwrap_or_default(),
                ..ClimateCommandRequest::default()
            }
        }
        Climate::Preset(name) => {
            let own = &listed.supported_custom_presets;
            let (number, own) = choose(&PRESETS, &listed.supported_presets, own, name)?;
            ClimateCommandRequest {
                has_preset: number.is_some(),
                preset: number.unwrap_or_default(),
                has_custom_preset: own.is_some(),
                custom_preset: own.unwrap_or_default(),
                ..ClimateCommandRequest::default()
            }
        }
        Climate::SwingMode(name) => {
            let (number, _) = choose(&SWING_MODES, &listed.supported_swing_modes, &[], name)?;
            ClimateCommandRequest {
                has_swing_mode: true,
                swing_mode: number.unwrap_or_default(),
                ..ClimateCommandRequest::default()
            }
        }
        // None of these devices has a command for on alone, and horizontal is
        // one of the swing modes.
        Climate::On(None) | Climate::SwingHorizontalMode(_) => {
            return Err(ControlError::NotSupported);
        }
    };
    let command = ClimateCommandRequest {
        key: listed.key,
        device_id: listed.device_id,
        ..command
    };
    Ok(command.body())
}

/// What stands for `name`: its number, or the word itself if the device has
/// made it up.
fn choose(
    common: &[&str],
    numbers: &[i32],
    own: &[String],
    name: &str,
) -> Result<(Option<i32>, Option<String>), ControlError> {
    if own.iter().any(|own| own == name) {
        return Ok((None, Some(name.to_owned())));
    }
    let mut numbers_there = numbers.iter().copied();
    if let Some(number) = numbers_there.find(|number| word(common, *number) == Some(name)) {
        return Ok((Some(number), None));
    }
    let all = words(common, numbers, own).join(", ");
    let why = format!("`{name}` is none of: {all}");
    Err(ControlError::Unsuitable(why))
}

fn to_mode(listed: &Listed, mode: HvacMode) -> Result<ClimateCommandRequest, ControlError> {
    let (number, _) = choose(&MODES, &listed.supported_modes, &[], mode.word())?;
    Ok(ClimateCommandRequest {
        has_mode: true,
        mode: number.unwrap_or_default(),
        ..ClimateCommandRequest::default()
    })
}

/// `to` in the degrees of the device.
fn for_the_device(listed: &Listed, to: Temperature) -> Temperature {
    let least = meant(listed.visual_min_temperature);
    let most = meant(listed.visual_max_temperature);
    let theirs = |celsius| from_celsius(listed.temperature_unit, celsius, least, most);
    match to {
        Temperature::To(to) => Temperature::To(theirs(to)),
        Temperature::Between(low, high) => Temperature::Between(theirs(low), theirs(high)),
    }
}

/// `command` with the temperature `to`, for a device that is in `mode` then.
/// One that `has_two` heats below the lower one and cools above the higher one.
fn to_temperature(
    command: ClimateCommandRequest,
    to: Temperature,
    mode: Option<&str>,
    has_two: bool,
) -> Result<ClimateCommandRequest, ControlError> {
    let (low, high) = match to {
        Temperature::To(to) if !has_two => {
            return Ok(ClimateCommandRequest {
                has_target_temperature: true,
                target_temperature: to as f32,
                ..command
            });
        }
        // The mode says which one is meant.
        Temperature::To(to) => match mode {
            Some(HEAT) => (Some(to), None),
            Some(COOL) => (None, Some(to)),
            _ => {
                let why = "one temperature is only possible when it heats or when it cools";
                return Err(ControlError::Unsuitable(why.to_owned()));
            }
        },
        Temperature::Between(low, high) => (Some(low), Some(high)),
    };
    Ok(ClimateCommandRequest {
        has_target_temperature_low: low.is_some(),
        target_temperature_low: low.unwrap_or_default() as f32,
        has_target_temperature_high: high.is_some(),
        target_temperature_high: high.unwrap_or_default() as f32,
        ..command
    })
}

#[cfg(test)]
mod tests {
    use super::{CAN_HAVE_TWO_TARGETS, Listed, message};
    use crate::adapter::session::Version;
    use crate::messages::{ClimateCommandRequest, ClimateStateResponse, Numbered};
    use cave_home_hub::ControlError;
    use cave_home_hub::command::{Climate, HvacMode, Temperature};

    const VERSION: Version = Version(1, 21);

    /// It heats below the lower temperature and cools above the higher one, so
    /// the mode says which of them a single one is.
    #[test]
    fn one_temperature_for_a_device_with_two() {
        let listed = Listed {
            supported_modes: vec![0, 1, 2, 3],
            visual_max_temperature: 30.0,
            feature_flags: CAN_HAVE_TWO_TARGETS,
            ..Listed::default()
        };
        let low = ClimateCommandRequest {
            has_target_temperature_low: true,
            target_temperature_low: 20.0,
            ..ClimateCommandRequest::default()
        };
        let high = ClimateCommandRequest {
            has_target_temperature_high: true,
            target_temperature_high: 20.0,
            ..ClimateCommandRequest::default()
        };
        let and_cools = ClimateCommandRequest {
            has_mode: true,
            mode: 2,
            ..high.clone()
        };
        let which = "one temperature is only possible when it heats or when it cools";
        for (current, wanted, expected) in [
            (3, None, Ok(low)),
            (2, None, Ok(high)),
            (3, Some(HvacMode::Cool), Ok(and_cools)),
            (1, None, Err(ControlError::Unsuitable(which.to_owned()))),
        ] {
            let state = ClimateStateResponse {
                mode: current,
                ..ClimateStateResponse::default()
            };
            let command = Climate::Temperature {
                to: Temperature::To(20.0),
                mode: wanted,
            };
            let told = message(&listed, VERSION, Some(&state), &command);
            assert_eq!(
                told,
                expected.map(|command| command.body()),
                "{current} {wanted:?}"
            );
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Heating and cooling (`components/esphome/climate.py`,
//! `components/climate/__init__.py`).
//!
//! Temperatures are in degrees Celsius, as there: a device that says another
//! unit is not converted.

use super::numbers::{finite, meant, round_to, whole};
use super::{Message, set};
use crate::adapter::line::Refusal;
use crate::adapter::session::Version;
use crate::adapter::wish::{ClimateWish, Wish};
use crate::messages::{
    ClimateCommandRequest, ClimateStateResponse, ListEntitiesClimateResponse, Numbered,
};
use cave_home_hub::Attributes;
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
const ACTIONS: [&str; 7] = ["off", "", "cooling", "heating", "idle", "drying", "fan"];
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
const AUTO: &str = "auto";

/// Since this version a device says in one number what it can.
const HAS_FLAGS: Version = Version(1, 13);

/// `ClimateFeature` in `model.py`
const CURRENT_TEMPERATURE: u32 = 1;
const CAN_HAVE_TWO_TARGETS: u32 = 1 << 1;
const HAS_TWO_TARGETS: u32 = 1 << 2;
const CURRENT_HUMIDITY: u32 = 1 << 3;
const TARGET_HUMIDITY: u32 = 1 << 4;
const ACTION: u32 = 1 << 5;

/// `ClimateEntityFeature`
const ONE_TARGET: u32 = 1;
const TARGET_RANGE: u32 = 2;
const HUMIDITY: u32 = 4;
const FAN_MODE: u32 = 8;
const PRESET_MODE: u32 = 16;
const SWING_MODE: u32 = 32;
const TURN_OFF: u32 = 128;
const TURN_ON: u32 = 256;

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

/// A temperature in the steps in which the device measures: whole degrees,
/// halves or tenths.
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
    if step >= 1.0 {
        json!(whole(value))
    } else if step >= 0.5 {
        json!((value * 2.0).round_ties_even() / 2.0)
    } else {
        json!(round_to(value, 1))
    }
}

/// The temperatures the device is to reach, by its mode.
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
    let one = if abilities & (CAN_HAVE_TWO_TARGETS | HAS_TWO_TARGETS) == 0 && mode != Some(AUTO) {
        finite(state.target_temperature)
    } else {
        match mode {
            Some(HEAT) => low,
            Some(COOL) => high,
            _ => None,
        }
    };
    let has_range = mode != Some(AUTO);
    Targets {
        one,
        low: low.filter(|_| has_range),
        high: high.filter(|_| has_range),
    }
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
    wish: &Wish,
) -> Result<Message, Refusal> {
    let mode = state.and_then(|is| word(&MODES, is.mode));
    let command = match wish {
        Wish::Toggle | Wish::TurnOn { .. } if mode == Some(OFF) || *wish != Wish::Toggle => {
            turned_on(listed)?
        }
        Wish::Toggle | Wish::TurnOff => to_mode(listed, OFF)?,
        Wish::Climate(ClimateWish::Mode(mode)) => to_mode(listed, mode)?,
        Wish::Climate(ClimateWish::Temperature { .. }) => {
            to_temperature(listed, version, mode, wish)?
        }
        Wish::Climate(ClimateWish::Humidity(humidity)) => {
            if features(listed, version) & HUMIDITY == 0 {
                return Err(Refusal::NotSupported);
            }
            let low = whole(meant(listed.visual_min_humidity));
            let high = whole(meant(listed.visual_max_humidity));
            if !(low..=high).contains(humidity) {
                let why = format!("{humidity} is not between {low} and {high}");
                return Err(Refusal::Invalid(why));
            }
            ClimateCommandRequest {
                has_target_humidity: true,
                target_humidity: f64::from(*humidity) as f32,
                ..ClimateCommandRequest::default()
            }
        }
        Wish::Climate(ClimateWish::Fan(name)) => {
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
        Wish::Climate(ClimateWish::Preset(name)) => {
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
        Wish::Climate(ClimateWish::Swing(name)) => {
            let (number, _) = choose(&SWING_MODES, &listed.supported_swing_modes, &[], name)?;
            ClimateCommandRequest {
                has_swing_mode: true,
                swing_mode: number.unwrap_or_default(),
                ..ClimateCommandRequest::default()
            }
        }
        _ => return Err(Refusal::NotSupported),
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
) -> Result<(Option<i32>, Option<String>), Refusal> {
    if own.iter().any(|own| own == name) {
        return Ok((None, Some(name.to_owned())));
    }
    let mut numbers_there = numbers.iter().copied();
    if let Some(number) = numbers_there.find(|number| word(common, *number) == Some(name)) {
        return Ok((Some(number), None));
    }
    let all = words(common, numbers, own);
    if all.is_empty() {
        return Err(Refusal::NotSupported);
    }
    let why = format!("`{name}` is none of: {}", all.join(", "));
    Err(Refusal::Invalid(why))
}

fn to_mode(listed: &Listed, name: &str) -> Result<ClimateCommandRequest, Refusal> {
    let (number, _) = choose(&MODES, &listed.supported_modes, &[], name)?;
    Ok(ClimateCommandRequest {
        has_mode: true,
        mode: number.unwrap_or_default(),
        ..ClimateCommandRequest::default()
    })
}

/// On is the only mode there is besides off, or else the first of these.
fn turned_on(listed: &Listed) -> Result<ClimateCommandRequest, Refusal> {
    let modes = words(&MODES, &listed.supported_modes, &[]);
    if !modes.contains(&OFF) {
        return Err(Refusal::NotSupported);
    }
    let mode = match *modes {
        [OFF, only] | [only, OFF] => Some(only),
        _ => ["heat_cool", HEAT, COOL]
            .into_iter()
            .find(|mode| modes.contains(mode)),
    };
    to_mode(listed, mode.ok_or(Refusal::NotSupported)?)
}

fn to_temperature(
    listed: &Listed,
    version: Version,
    current_mode: Option<&str>,
    wish: &Wish,
) -> Result<ClimateCommandRequest, Refusal> {
    let Wish::Climate(ClimateWish::Temperature {
        mode,
        target,
        low,
        high,
    }) = wish
    else {
        return Err(Refusal::NotSupported);
    };
    let features = features(listed, version);
    if target.is_some() && features & ONE_TARGET == 0
        || (low.is_some() || high.is_some()) && features & TARGET_RANGE == 0
    {
        return Err(Refusal::NotSupported);
    }
    if low.zip(*high).is_some_and(|(low, high)| low > high) {
        let why = "the lower temperature is above the higher one";
        return Err(Refusal::Invalid(why.to_owned()));
    }
    let coldest = finite(listed.visual_min_temperature).unwrap_or(f64::NEG_INFINITY);
    let warmest = finite(listed.visual_max_temperature).unwrap_or(f64::INFINITY);
    let mut wanted = [target, low, high].into_iter().flatten();
    if let Some(wrong) = wanted.find(|value| !(coldest..=warmest).contains(*value)) {
        let why = format!("{wrong} is not between {coldest} and {warmest}");
        return Err(Refusal::Invalid(why));
    }

    let mut command = match mode {
        Some(mode) => to_mode(listed, mode)?,
        None => ClimateCommandRequest::default(),
    };
    let (mut low, mut high) = (*low, *high);
    if let Some(target) = *target {
        if features & TARGET_RANGE == 0 {
            command.has_target_temperature = true;
            command.target_temperature = target as f32;
        } else {
            // It has two targets, and the mode says which one is meant.
            match mode.as_deref().or(current_mode) {
                Some(HEAT) => low = low.or(Some(target)),
                Some(COOL) => high = high.or(Some(target)),
                _ => {
                    let why = "one temperature is only possible when it heats or when it cools";
                    return Err(Refusal::Invalid(why.to_owned()));
                }
            }
        }
    }
    if let Some(low) = low {
        command.has_target_temperature_low = true;
        command.target_temperature_low = low as f32;
    }
    if let Some(high) = high {
        command.has_target_temperature_high = true;
        command.target_temperature_high = high as f32;
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::{CAN_HAVE_TWO_TARGETS, Listed, message};
    use crate::adapter::line::Refusal;
    use crate::adapter::session::Version;
    use crate::adapter::wish::{ClimateWish, Wish};
    use crate::messages::{ClimateCommandRequest, ClimateStateResponse, Numbered};

    const VERSION: Version = Version(1, 14);

    #[test]
    fn on_is_the_only_mode_besides_off_or_the_best_one() {
        for (supported_modes, expected) in [
            // It dries, and nothing else.
            (vec![0, 5], Ok(5)),
            (vec![4, 0], Ok(4)),
            (vec![0, 2, 3, 5], Ok(3)),
            (vec![0, 1, 2, 3], Ok(1)),
            (vec![0, 4, 5], Err(Refusal::NotSupported)),
            // It cannot be switched off, so it is on.
            (vec![3], Err(Refusal::NotSupported)),
            (vec![2, 3], Err(Refusal::NotSupported)),
        ] {
            let listed = Listed {
                supported_modes,
                ..Listed::default()
            };
            let told = message(&listed, VERSION, None, &Wish::TurnOn { brightness: None });
            let expected = expected.map(|mode| {
                let command = ClimateCommandRequest {
                    has_mode: true,
                    mode,
                    ..ClimateCommandRequest::default()
                };
                command.body()
            });
            assert_eq!(told, expected, "{:?}", listed.supported_modes);
        }
    }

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
            (3, Some("cool"), Ok(and_cools)),
            (1, None, Err(Refusal::Invalid(which.to_owned()))),
        ] {
            let state = ClimateStateResponse {
                mode: current,
                ..ClimateStateResponse::default()
            };
            let wish = Wish::Climate(ClimateWish::Temperature {
                mode: wanted.map(str::to_owned),
                target: Some(20.0),
                low: None,
                high: None,
            });
            let told = message(&listed, VERSION, Some(&state), &wish);
            assert_eq!(
                told,
                expected.map(|command| command.body()),
                "{current} {wanted:?}"
            );
        }
    }
}

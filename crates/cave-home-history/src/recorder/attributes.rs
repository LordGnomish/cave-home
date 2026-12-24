// SPDX-License-Identifier: Apache-2.0
//! Which attributes have a history of their own.
//!
//! In its history Home Assistant draws lines for the attributes of `climate`,
//! `humidifier` and `water_heater` (`src/data/history.ts` of the frontend,
//! `LINE_ATTRIBUTES_TO_KEEP`). The others here are ours: brightness and white
//! of a light, where a cover or a valve stands, how fast a fan turns, and the
//! battery of whatever has it as an attribute. What an `event` was is in the
//! logbook of Home Assistant as well (`components/logbook/const.py`,
//! `EXPOSED_STATE_ATTRIBUTES`): its state is only when it happened.

use super::LONGEST;
use crate::store::{EVENT_TYPE, LAST_RESET, Number, Value};
use serde_json::Value as Json;

/// The name of an attribute, and its unit.
pub type Part = (&'static str, Option<&'static str>);

/// The home has no other unit for temperatures.
const DEGREES: Option<&str> = Some("°C");
const PERCENT: Option<&str> = Some("%");

const HEATED: [Part; 4] = [
    ("current_temperature", DEGREES),
    ("temperature", DEGREES),
    ("target_temp_low", DEGREES),
    ("target_temp_high", DEGREES),
];
const MOIST: [Part; 2] = [("current_humidity", PERCENT), ("humidity", PERCENT)];
const PLACED: [Part; 2] = [
    ("current_position", PERCENT),
    ("current_tilt_position", PERCENT),
];
/// Of whatever has them.
const ALL: [Part; 2] = [("battery_level", PERCENT), (LAST_RESET, None)];

/// The attributes of the entity `id` that are kept.
pub fn kept(id: &str) -> impl Iterator<Item = Part> {
    let of_kind: [&[Part]; 3] = match id.split('.').next().unwrap_or(id) {
        "light" => [
            &[("brightness", None), ("color_temp_kelvin", Some("K"))],
            &[],
            &[],
        ],
        "climate" => [&HEATED, &MOIST, &[("hvac_action", None)]],
        "humidifier" => [&MOIST, &[("mode", None), ("action", None)], &[]],
        "water_heater" => [&HEATED, &[], &[]],
        "cover" | "valve" => [&PLACED, &[], &[]],
        "event" => [&[(EVENT_TYPE, None)], &[], &[]],
        "fan" => [&[("percentage", PERCENT)], &[], &[]],
        _ => [&[], &[], &[]],
    };
    of_kind.into_iter().flatten().copied().chain(ALL)
}

/// What an attribute says. `None` if it is not there, or no number and no word.
pub fn value(json: &Json) -> Option<Value> {
    match json {
        Json::Number(number) => Number::parse(&number.to_string()).map(Value::Number),
        Json::String(word) if !word.is_empty() && word.chars().count() <= LONGEST => {
            Some(Value::Word(word.as_str().into()))
        }
        _ => None,
    }
}

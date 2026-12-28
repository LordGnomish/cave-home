// SPDX-License-Identifier: Apache-2.0
//! The state and the attributes of an entity, from what its device has said, as
//! Home Assistant shows them (`components/matter`, and `state_attributes` and
//! `capability_attributes` of the domains, release 2026.5.2).

use super::kinds::{Kind, Measure, ON_OFF_LIGHT, Shows, When};
use super::picture::{COMMANDS, FEATURES, Picture};
use super::tell::{CAN_UNBOLT, MODES, has_time, levels, rounded};
use crate::tlv::Value as Said;
use cave_home_hub::Attributes;
use cave_home_hub::feature::climate::{
    TARGET_TEMPERATURE, TARGET_TEMPERATURE_RANGE, TURN_OFF, TURN_ON,
};
use cave_home_hub::feature::cover::{CLOSE, OPEN, SET_POSITION, SET_TILT_POSITION, STOP};
use cave_home_hub::feature::light::TRANSITION;
use cave_home_hub::feature::lock;
use serde_json::{Value, json};

const LEVEL: u32 = 0x08;
const COLOR: u32 = 0x300;
const DOOR_LOCK: u32 = 0x101;
const COVERING: u32 = 0x102;
const THERMOSTAT: u32 = 0x201;

/// A state, `None` if it is not known, and what goes with it.
pub type Shown = (Option<String>, Attributes);

fn named<const N: usize>(attributes: [(&str, Value); N]) -> Attributes {
    let owned = |(name, value): (&str, Value)| (name.to_owned(), value);
    attributes.into_iter().map(owned).collect()
}

fn on_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// What `kind` of `endpoint` shows now.
pub fn shown(picture: &Picture, endpoint: u16, kind: &Kind) -> Shown {
    let (cluster, attribute) = kind.about;
    let value = picture.get(endpoint, cluster, attribute);
    let (state, mut attributes) = match kind.shows {
        Shows::Light => {
            let is_on = value.and_then(Said::truth);
            let attributes = light(picture, endpoint, is_on == Some(true));
            (is_on.map(on_off), attributes)
        }
        Shows::Switch => (value.and_then(Said::truth).map(on_off), Attributes::new()),
        Shows::Cover => cover(picture, endpoint),
        Shows::Lock => {
            let state = value.and_then(Said::number::<u8>);
            let state = state.and_then(|state| match state {
                // Not fully locked is not locked.
                0 | 2 => Some("unlocked"),
                1 => Some("locked"),
                3 => Some("open"),
                _ => None,
            });
            let features: u32 = picture.number(endpoint, DOOR_LOCK, FEATURES).unwrap_or(0);
            let can = if features & CAN_UNBOLT != 0 {
                lock::OPEN
            } else {
                0
            };
            // How long the code is that somebody has to type who is not there.
            let wants_code = picture.get(endpoint, DOOR_LOCK, 0x33) == Some(&Said::Bool(true));
            let length = |attribute| picture.number::<u8>(endpoint, DOOR_LOCK, attribute);
            let lengths = length(0x18).zip(length(0x17)).filter(|_| wants_code);
            let code = lengths.map(|(least, most)| format!("^\\d{{{least},{most}}}$"));
            let attributes = named([
                ("supported_features", json!(can)),
                ("code_format", json!(code)),
            ]);
            (state.map(str::to_owned), attributes)
        }
        Shows::Climate => climate(picture, endpoint),
        Shows::Button => (
            None,
            named([
                ("event_types", json!(presses(picture, endpoint))),
                ("event_type", Value::Null),
            ]),
        ),
        Shows::Binary(when) => (
            value.and_then(|value| is_so(value, when)).map(on_off),
            Attributes::new(),
        ),
        Shows::Sensor {
            measure,
            unit,
            is_total,
        } => {
            let class = if is_total {
                "total_increasing"
            } else {
                "measurement"
            };
            let attributes = named([
                ("unit_of_measurement", json!(unit)),
                ("state_class", json!(class)),
            ]);
            (value.and_then(|value| measured(value, measure)), attributes)
        }
    };
    if let Some(class) = kind.class {
        attributes.insert("device_class".to_owned(), json!(class));
    }
    if kind.key == "RainSensor" {
        // Not in Home Assistant. By its class it would be a leak.
        attributes.insert("danger".to_owned(), json!(false));
    }
    (state, attributes)
}

fn is_so(value: &Said, when: When) -> Option<bool> {
    let number = || value.number::<u32>();
    Some(match when {
        When::True => value.truth()?,
        When::False => !value.truth()?,
        When::FirstBit => number()? & 1 == 1,
        When::NotZero => number()? != 0,
        // Open, jammed or forced open; closed; anything else is an error.
        When::DoorOpen => match number()? {
            0 | 2 | 3 => true,
            1 => false,
            _ => return None,
        },
    })
}

/// A number as Python writes it: with a point, and as short as it can be.
fn float(value: f64) -> String {
    format!("{value:?}")
}

fn measured(value: &Said, measure: Measure) -> Option<String> {
    Some(match measure {
        Measure::Over(divisor) => float(value.measure()? / f64::from(divisor)),
        Measure::Thousandths(digits) => with_point(value.number()?, digits),
        Measure::FirstThousandths(digits) => with_point(value.get(0)?.number()?, digits),
        Measure::Half => (value.number::<i32>()? / 2).to_string(),
        Measure::Lux => {
            let lux = 10_f64.powf((value.measure()? - 1.0) / 10_000.0);
            float((lux * 10.0).round_ties_even() / 10.0)
        }
        Measure::Plain => float(value.measure()?),
    })
}

/// A whole number with a point before its last `digits` digits, and without the
/// noughts at its end but for one, as Home Assistant 2026.12.3 writes it.
fn with_point(number: i64, digits: usize) -> String {
    let sign = if number < 0 { "-" } else { "" };
    let text = format!("{:0>width$}", number.unsigned_abs(), width = digits + 1);
    let (whole, rest) = text.split_at(text.len() - digits);
    let rest = rest.trim_end_matches('0');
    format!("{sign}{whole}.{}", if rest.is_empty() { "0" } else { rest })
}

/// The colour temperature in Kelvin for one in mireds
/// (`color_temperature_mired_to_kelvin`, `util/color.py`).
fn kelvin(mireds: u16) -> Option<u32> {
    1_000_000_u32.checked_div(u32::from(mireds))
}

fn light(picture: &Picture, endpoint: u16, is_on: bool) -> Attributes {
    let number = |attribute| picture.number::<u16>(endpoint, COLOR, attribute);
    let can = number(0x400A).filter(|_| picture.get(endpoint, COLOR, 8).is_some());
    let can = can.unwrap_or(0);
    // A lamp that says that it can only be switched may have a brightness that
    // does nothing.
    let can_dim =
        picture.get(endpoint, LEVEL, 0).is_some() && picture.kinds(endpoint) != [ON_OFF_LIGHT];
    let colors = [(0x10, "color_temp"), (0x01, "hs"), (0x08, "xy")];
    let mut modes: Vec<&str> = colors
        .iter()
        .filter(|(bit, _)| can & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    if modes.is_empty() {
        modes.push(if can_dim { "brightness" } else { "onoff" });
    }
    let has_color = modes.contains(&"hs") || modes.contains(&"xy");
    let mode = if has_color {
        let said = match number(8) {
            Some(0) => Some("hs"),
            Some(1) => Some("xy"),
            Some(2) => Some("color_temp"),
            _ => None,
        };
        said.filter(|mode| modes.contains(mode))
    } else {
        modes.first().copied()
    };
    let mode = mode.filter(|_| is_on);
    let can_wait = modes != ["onoff"] && has_time(picture, endpoint);
    let features = if can_wait { TRANSITION } else { 0 };
    let mut attributes = named([
        ("supported_color_modes", json!(modes)),
        ("color_mode", json!(mode)),
        ("supported_features", json!(features)),
    ]);
    if can_dim {
        let level = picture.number::<u8>(endpoint, LEVEL, 0).filter(|_| is_on);
        let (least, most) = levels(picture, endpoint);
        let brightness = level.map(|level| {
            let part = (f64::from(level) - least) / (most - least).max(1.0);
            rounded::<u8>((part * 255.0).clamp(0.0, 255.0))
        });
        attributes.extend(named([("brightness", json!(brightness))]));
    }
    if modes.contains(&"color_temp") {
        let known = number(7).filter(|_| mode == Some("color_temp"));
        // What Home Assistant assumes for a lamp that does not say it.
        let warmest = number(0x400C).and_then(kelvin).unwrap_or(2000);
        let coldest = number(0x400B).and_then(kelvin).unwrap_or(6535);
        attributes.extend(named([
            ("min_color_temp_kelvin", json!(warmest)),
            ("max_color_temp_kelvin", json!(coldest)),
            ("color_temp_kelvin", json!(known.and_then(kelvin))),
        ]));
    }
    let rounded_to = |value: f64, places: f64| (value * places).round_ties_even() / places;
    let pair = |name: &str, first, second, turn: &dyn Fn(u16, u16) -> [f64; 2]| {
        let both = number(first).zip(number(second));
        let both = both.filter(|_| mode == Some(name));
        json!(both.map(|(first, second)| turn(first, second)))
    };
    if modes.contains(&"hs") {
        let hs = pair("hs", 0, 1, &|hue, saturation| {
            let hue = f64::from(hue) * 360.0 / 254.0;
            let saturation = f64::from(saturation) * 100.0 / 254.0;
            [rounded_to(hue, 1000.0), rounded_to(saturation, 1000.0)]
        });
        attributes.extend(named([("hs_color", hs)]));
    }
    if modes.contains(&"xy") {
        let xy = pair("xy", 3, 4, &|x, y| {
            [x, y].map(|part| rounded_to(f64::from(part) / 65_536.0, 1000.0))
        });
        attributes.extend(named([("xy_color", xy)]));
    }
    attributes
}

fn cover(picture: &Picture, endpoint: u16) -> Shown {
    let number = |attribute| picture.number::<u16>(endpoint, COVERING, attribute);
    // The device counts how far it is closed, in hundredths of a percent.
    let open = |attribute| {
        let closed = number(attribute)?.min(10_000);
        Some(100 - closed / 100)
    };
    let (lift, tilt) = (open(14), open(15));
    let state = match number(10).map(|moves| moves & 0x3) {
        Some(1) => Some("opening"),
        Some(2) => Some("closing"),
        Some(_) => lift.map(|lift| if lift == 0 { "closed" } else { "open" }),
        None => None,
    };
    let class = match number(0) {
        Some(0..=3) => "shade",
        Some(5) => "curtain",
        Some(7 | 8) => "blind",
        _ => "awning",
    };
    let accepted = picture.get(endpoint, COVERING, COMMANDS);
    let accepted = accepted.and_then(Said::items).unwrap_or_default();
    let can = |number: u32| accepted.contains(&Said::from(number));
    let mut features = OPEN | CLOSE | STOP;
    for (number, feature) in [(5, SET_POSITION), (8, SET_TILT_POSITION)] {
        if can(number) {
            features |= feature;
        }
    }
    let mut attributes = named([
        ("device_class", json!(class)),
        ("supported_features", json!(features)),
    ]);
    for (name, attribute, value) in [
        ("current_position", 14, lift),
        ("current_tilt_position", 15, tilt),
    ] {
        if picture.get(endpoint, COVERING, attribute).is_some() {
            attributes.insert(name.to_owned(), json!(value));
        }
    }
    (state.map(str::to_owned), attributes)
}

fn climate(picture: &Picture, endpoint: u16) -> Shown {
    let number = |attribute| picture.number::<i32>(endpoint, THERMOSTAT, attribute);
    // In hundredths of a degree. The home shows tenths.
    let degrees = |attribute| {
        let value = f64::from(number(attribute)?) / 10.0;
        Some(value.round_ties_even() / 10.0)
    };
    let features: u32 = picture
        .number(endpoint, THERMOSTAT, FEATURES)
        .unwrap_or_default();
    let is_off = picture.get(endpoint, 0x06, 0) == Some(&Said::Bool(false));
    let mode = number(0x1C).map(|mode| match mode {
        _ if is_off => "off",
        1 => "heat_cool",
        // Cooling, and cooling ahead of time.
        3 | 6 => "cool",
        // Heating, and heating in an emergency.
        4 | 5 => "heat",
        7 => "fan_only",
        8 => "dry",
        _ => "off",
    });
    let running = number(0x29).filter(|running| *running != 0 && !is_off);
    let action = running.map(|running| match running {
        heats if heats & 0x09 != 0 => "heating",
        cools if cools & 0x12 != 0 => "cooling",
        blows if blows & 0x64 != 0 => "fan",
        _ => "off",
    });
    let is_cool = mode == Some("cool");
    let is_both = mode == Some("heat_cool");
    let modes = MODES
        .iter()
        .filter(|(_, _, needs)| features & needs == *needs);
    let modes: Vec<&str> = modes.map(|(_, mode, _)| mode.word()).collect();
    let single = degrees(if is_cool { 0x11 } else { 0x12 }).filter(|_| !is_both);
    let least = degrees(if is_cool { 5 } else { 3 }).unwrap_or(7.0);
    let most = degrees(if is_cool || is_both { 6 } else { 4 }).unwrap_or(35.0);
    let has_range = features & 0x20 != 0;
    let range = if has_range {
        TARGET_TEMPERATURE_RANGE
    } else {
        0
    };
    let on = if modes.len() > 1 { TURN_ON } else { 0 };
    let can = TARGET_TEMPERATURE | range | TURN_OFF | on;
    let humidity = picture.number::<i32>(endpoint, 0x405, 0);
    let mut attributes = named([
        ("hvac_modes", json!(modes)),
        ("min_temp", json!(least)),
        ("max_temp", json!(most)),
        ("current_temperature", json!(degrees(0))),
        ("temperature", json!(single)),
        ("supported_features", json!(can)),
    ]);
    if has_range {
        let high = degrees(0x11).filter(|_| is_both);
        let low = degrees(0x12).filter(|_| is_both);
        attributes.extend(named([
            ("target_temp_high", json!(high)),
            ("target_temp_low", json!(low)),
        ]));
    }
    if let Some(action) = action {
        attributes.extend(named([("hvac_action", json!(action))]));
    }
    if let Some(humidity) = humidity {
        let humidity = f64::from(humidity) / 100.0;
        attributes.extend(named([("current_humidity", json!(humidity))]));
    }
    (mode.map(str::to_owned), attributes)
}

/// The number of the features of a switch (1.13.4 of the application clusters).
const LATCHES: u32 = 0x01;
const IS_MOMENTARY: u32 = 0x02;
const SAYS_RELEASE: u32 = 0x04;
const SAYS_LONG: u32 = 0x08;
const COUNTS: u32 = 0x10;

/// What a button can say.
pub fn presses(picture: &Picture, endpoint: u16) -> Vec<String> {
    let features: u32 = picture.number(endpoint, 0x3B, FEATURES).unwrap_or(0);
    let has = |feature| features & feature != 0;
    let mut types = Vec::new();
    if has(LATCHES) {
        types.push("switch_latched".to_owned());
    } else if has(COUNTS) {
        let most = picture.number::<u8>(endpoint, 0x3B, 2).unwrap_or(2);
        let most = if most == 0 { 2 } else { most.min(8) };
        types.extend((1..=most).map(|count| format!("multi_press_{count}")));
    } else if has(IS_MOMENTARY) {
        types.push("initial_press".to_owned());
        if has(SAYS_RELEASE) {
            types.push("short_release".to_owned());
        }
    }
    if has(SAYS_LONG) {
        types.extend(["long_press", "long_release"].map(str::to_owned));
    }
    types
}

/// What the event `number` of a switch is called, and the names of what is in
/// it.
pub fn press(number: u32, data: &Said) -> Option<(String, Attributes)> {
    let (name, fields): (&str, &[&str]) = match number {
        0 => ("switch_latched", &["newPosition"]),
        1 => ("initial_press", &["newPosition"]),
        2 => ("long_press", &["newPosition"]),
        3 => ("short_release", &["previousPosition"]),
        4 => ("long_release", &["previousPosition"]),
        6 => ("", &["previousPosition", "totalNumberOfPressesCounted"]),
        _ => return None,
    };
    let known = (0..).zip(fields).filter_map(|(tag, name)| {
        let value = data.get(tag)?.number::<u32>()?;
        Some(((*name).to_owned(), json!(value)))
    });
    let count = data.get(1).and_then(Said::number::<u32>).unwrap_or(1);
    let name = match name {
        "" => format!("multi_press_{count}"),
        name => name.to_owned(),
    };
    Some((name, known.collect()))
}

/// Who has locked or unlocked a door last, from the event that says so.
pub fn locked_by(data: &Said) -> &'static str {
    let source = data.get(1).and_then(Said::number::<usize>);
    let known = [
        "Unspecified",
        "Manual",
        "Proprietary Remote",
        "Keypad",
        "Auto",
        "Button",
        "Schedule",
        "Remote",
        "RFID",
        "Biometric",
        "Aliro",
    ];
    source
        .and_then(|source| known.get(source).copied())
        .unwrap_or("Unknown")
}

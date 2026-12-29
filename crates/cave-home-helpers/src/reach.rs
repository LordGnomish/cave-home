// SPDX-License-Identifier: Apache-2.0
//! What has to be asked of an entity so that it is as a scene wants it
//! (`components/<domain>/reproduce_state.py`).
//!
//! A scene writes no states: a lamp is on when the lamp says so. Here is only
//! decided which services are called; what is as it should be already is left
//! alone.

use crate::kinds::Data;
use crate::value;
use cave_home_hub::Attributes;
use serde_json::{Value, json};

/// A state, as a scene wants it or as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub state: String,
    pub attributes: Attributes,
}

impl Shown {
    fn get(&self, name: &str) -> Option<&Value> {
        self.attributes.get(name).filter(|value| !value.is_null())
    }

    fn is_same_in(&self, other: &Self, names: &[&str]) -> bool {
        names.iter().all(|name| self.get(name) == other.get(name))
    }

    /// Those of `names` that it has.
    fn some(&self, names: &[&str]) -> Data {
        let has = |name: &&str| Some(((*name).to_owned(), self.get(name)?.clone()));
        names.iter().filter_map(has).collect()
    }
}

/// A service of the domain of the entity, and what it is given besides the
/// entity.
pub type Call = (&'static str, Data);

/// The domains whose entities can be brought into a state.
pub const DOMAINS: [&str; 16] = [
    "climate",
    "counter",
    "cover",
    "fan",
    "input_boolean",
    "input_datetime",
    "input_number",
    "input_select",
    "input_text",
    "light",
    "lock",
    "number",
    "select",
    "switch",
    "text",
    "timer",
];

const COLOURS: [&str; 6] = [
    "hs_color",
    "color_temp_kelvin",
    "rgb_color",
    "rgbw_color",
    "rgbww_color",
    "xy_color",
];

fn call<const N: usize>(service: &'static str, data: [(&str, Value); N]) -> Vec<Call> {
    vec![(service, crate::kinds::data(data))]
}

/// The calls that bring an entity of `domain` from `is` to `wanted`, one after
/// the other. `None` if `wanted` is no state it could have.
pub fn calls(
    domain: &str,
    is: &Shown,
    wanted: &Shown,
    transition: Option<f64>,
) -> Option<Vec<Call>> {
    let is_there = is.state == wanted.state;
    let state = wanted.state.as_str();
    let unless_there = |calls| Some(if is_there { Vec::new() } else { calls });
    match domain {
        "light" => light(is, wanted, transition),
        "cover" => cover(is, wanted),
        "fan" => fan(is, wanted),
        "climate" => Some(climate(wanted)),
        "switch" | "input_boolean" => match state {
            "on" => unless_there(call("turn_on", [])),
            "off" => unless_there(call("turn_off", [])),
            _ => None,
        },
        "lock" => match state {
            "locked" | "locking" => unless_there(call("lock", [])),
            "unlocked" | "unlocking" => unless_there(call("unlock", [])),
            "open" | "opening" => unless_there(call("open", [])),
            _ => None,
        },
        "input_number" | "number" => {
            let number = value::number(&json!(state))?;
            unless_there(call("set_value", [("value", json!(number))]))
        }
        "input_text" | "text" => unless_there(call("set_value", [("value", json!(state))])),
        "select" => {
            let options = is.get("options").and_then(Value::as_array)?;
            options.contains(&json!(state)).then_some(())?;
            unless_there(call("select_option", [("option", json!(state))]))
        }
        "input_select" => {
            if is_there && is.is_same_in(wanted, &["options"]) {
                return Some(Vec::new());
            }
            let options = wanted.get("options").cloned().into_iter();
            let mut calls: Vec<Call> = options
                .flat_map(|options| call("set_options", [("options", options)]))
                .collect();
            calls.extend(call("select_option", [("option", json!(state))]));
            Some(calls)
        }
        "input_datetime" => {
            let has = |name| is.get(name) == Some(&json!(true));
            let name = match (has("has_date"), has("has_time")) {
                (true, true) => value::date_time(state).map(|_| "datetime"),
                (true, false) => value::date(state).map(|_| "date"),
                _ => value::time_of_day(state).map(|_| "time"),
            }?;
            unless_there(call("set_datetime", [(name, json!(state))]))
        }
        "counter" => {
            // One below nought is no state for a scene there.
            let count: i64 = state.parse().ok().filter(|count| *count >= 0)?;
            unless_there(call("set_value", [("value", json!(count))]))
        }
        "timer" => {
            if is_there && is.is_same_in(wanted, &["duration"]) {
                return Some(Vec::new());
            }
            match state {
                "active" => Some(vec![("start", wanted.some(&["duration"]))]),
                "paused" => Some(call("pause", [])),
                "idle" => Some(call("cancel", [])),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether `wanted` opens an entity of `domain`: a cover, by however little, or a
/// lock. A number may be a text, as in the call, and what turns the slats of a
/// blind moves a door.
pub fn opens(domain: &str, wanted: &Shown) -> bool {
    let state = wanted.state.as_str();
    match domain {
        "cover" => {
            let goes_up = |part: &Movement| {
                let position = wanted.get(part.attribute).and_then(value::number);
                position.is_some_and(|open| open > 0.0)
            };
            matches!(state, "open" | "opening") || [WHOLE, SLATS].iter().any(goes_up)
        }
        "lock" => matches!(state, "unlocked" | "unlocking" | "open" | "opening"),
        _ => false,
    }
}

/// The colour that stands for a `color_mode`: the attribute with it, and what
/// the service calls it.
fn colour_of(mode: &str) -> Option<(&'static str, &'static str)> {
    Some(match mode {
        "color_temp" => ("color_temp_kelvin", "color_temp_kelvin"),
        "hs" => ("hs_color", "hs_color"),
        "rgb" => ("rgb_color", "rgb_color"),
        "rgbw" => ("rgbw_color", "rgbw_color"),
        "rgbww" => ("rgbww_color", "rgbww_color"),
        "white" => ("brightness", "white"),
        "xy" => ("xy_color", "xy_color"),
        _ => return None,
    })
}

fn light(is: &Shown, wanted: &Shown, transition: Option<f64>) -> Option<Vec<Call>> {
    let service = match wanted.state.as_str() {
        "on" => "turn_on",
        "off" => "turn_off",
        _ => return None,
    };
    // Scenes from before there were modes have none.
    let mode = wanted.get("color_mode").and_then(Value::as_str);
    let mode = mode.filter(|mode| *mode != "unknown");
    let is_mode = |mode| is.get("color_mode") == Some(&json!(mode));
    if is.state == wanted.state
        && mode.is_none_or(is_mode)
        && is.is_same_in(wanted, &["brightness", "effect"])
        && is.is_same_in(wanted, &COLOURS)
    {
        return Some(Vec::new());
    }
    let mut data = Data::new();
    if let Some(transition) = transition {
        data.insert("transition".to_owned(), json!(transition));
    }
    if service == "turn_on" {
        data.extend(wanted.some(&["brightness", "effect"]));
        if let Some(mode) = mode {
            if let Some((attribute, name)) = colour_of(mode) {
                data.insert(name.to_owned(), wanted.get(attribute)?.clone());
            }
        } else if let Some(colour) = COLOURS.iter().find(|name| wanted.get(name).is_some()) {
            data.extend(wanted.some(&[colour]));
        }
    }
    Some(vec![(service, data)])
}

/// What a cover can do (`CoverEntityFeature`).
#[derive(Clone, Copy)]
struct Can(u64);

impl Can {
    const OPEN: u64 = 1;
    const CLOSE: u64 = 2;
    const SET_POSITION: u64 = 4;
    const OPEN_TILT: u64 = 16;
    const CLOSE_TILT: u64 = 32;
    const SET_TILT_POSITION: u64 = 128;

    fn of(cover: &Shown) -> Self {
        if let Some(features) = cover.get("supported_features").and_then(Value::as_u64) {
            return Self(features);
        }
        let mut can = 0;
        if cover.attributes.contains_key("current_position") {
            can |= Self::SET_POSITION | Self::OPEN | Self::CLOSE;
        }
        if cover.attributes.contains_key("current_tilt_position") {
            can |= Self::SET_TILT_POSITION | Self::OPEN_TILT | Self::CLOSE_TILT;
        }
        Self(if can == 0 {
            Self::OPEN | Self::CLOSE
        } else {
            can
        })
    }

    const fn has(self, feature: u64) -> bool {
        self.0 & feature != 0
    }
}

/// One of the two things a cover moves: the whole of it, or its slats.
struct Movement {
    /// The attribute with where it is.
    attribute: &'static str,
    /// What the service calls that.
    position: &'static str,
    set: (u64, &'static str),
    open: (u64, &'static str),
    close: (u64, &'static str),
}

/// The attributes with where the slats of a cover are when they are open, and
/// when they are closed.
const SLATS_OPEN: &str = "open_tilt_position";
const SLATS_CLOSED: &str = "closed_tilt_positions";

const WHOLE: Movement = Movement {
    attribute: "current_position",
    position: "position",
    set: (Can::SET_POSITION, "set_cover_position"),
    open: (Can::OPEN, "open_cover"),
    close: (Can::CLOSE, "close_cover"),
};

const SLATS: Movement = Movement {
    attribute: "current_tilt_position",
    position: "tilt_position",
    set: (Can::SET_TILT_POSITION, "set_cover_tilt_position"),
    open: (Can::OPEN_TILT, "open_cover_tilt"),
    close: (Can::CLOSE_TILT, "close_cover_tilt"),
};

impl Movement {
    /// To where `wanted` says, if it does and the cover can.
    fn to_position(&self, wanted: &Shown, can: Can) -> Vec<Call> {
        let Some(position) = wanted.get(self.attribute) else {
            return Vec::new();
        };
        if can.has(self.set.0) {
            call(self.set.1, [(self.position, position.clone())])
        } else if *position == json!(0) && can.has(self.close.0) {
            call(self.close.1, [])
        } else if *position == json!(100) && can.has(self.open.0) {
            call(self.open.1, [])
        } else {
            Vec::new()
        }
    }

    /// To one of its two ends, which is at `position`.
    fn to_end(&self, opens: bool, position: Value, can: Can) -> Vec<Call> {
        let (feature, service) = if opens { self.open } else { self.close };
        if can.has(feature) {
            call(service, [])
        } else if can.has(self.set.0) {
            call(self.set.1, [(self.position, position)])
        } else {
            Vec::new()
        }
    }
}

fn cover(is: &Shown, wanted: &Shown) -> Option<Vec<Call>> {
    let opens = match wanted.state.as_str() {
        "open" | "opening" => true,
        "closed" | "closing" => false,
        _ => return None,
    };
    if is.state == wanted.state && is.is_same_in(wanted, &[WHOLE.attribute, SLATS.attribute]) {
        return Some(Vec::new());
    }
    let can = Can::of(is);
    let (whole, slats) = (
        WHOLE.to_position(wanted, can),
        SLATS.to_position(wanted, can),
    );
    let end = json!(if opens { 100 } else { 0 });
    // Slats can be closed at both ends, and open between them.
    let slats_at = if opens {
        is.get(SLATS_OPEN).cloned()
    } else {
        is.get(SLATS_CLOSED).and_then(|all| all.get(0)).cloned()
    };
    let slats_at = slats_at.unwrap_or_else(|| end.clone());
    let whole_end = whole.is_empty().then(|| WHOLE.to_end(opens, end, can));
    let slats_end = slats.is_empty().then(|| SLATS.to_end(opens, slats_at, can));
    let ends = whole_end.into_iter().chain(slats_end).flatten();
    Some(whole.into_iter().chain(slats).chain(ends).collect())
}

fn fan(is: &Shown, wanted: &Shown) -> Option<Vec<Call>> {
    let is_other = |name: &str| wanted.get(name) != is.get(name);
    match wanted.state.as_str() {
        "off" if is.state == "off" => Some(Vec::new()),
        "off" => Some(call("turn_off", [])),
        "on" => {
            let mut calls = Vec::new();
            if is.state == "on" {
                for (name, service) in [
                    ("percentage", "set_percentage"),
                    ("preset_mode", "set_preset_mode"),
                ] {
                    let data = wanted.some(&[name]);
                    if !data.is_empty() && is_other(name) {
                        calls.push((service, data));
                    }
                }
            } else {
                calls.push(("turn_on", wanted.some(&["percentage", "preset_mode"])));
            }
            for (name, service) in [("direction", "set_direction"), ("oscillating", "oscillate")] {
                let data = wanted.some(&[name]);
                // What a scene does not say about these is left as it is.
                if !data.is_empty() && is_other(name) {
                    calls.push((service, data));
                }
            }
            Some(calls)
        }
        _ => None,
    }
}

fn climate(wanted: &Shown) -> Vec<Call> {
    const MODES: [&str; 7] = [
        "off",
        "heat",
        "cool",
        "heat_cool",
        "auto",
        "dry",
        "fan_only",
    ];
    let mut calls = if MODES.contains(&wanted.state.as_str()) {
        call("set_hvac_mode", [("hvac_mode", json!(wanted.state))])
    } else {
        Vec::new()
    };
    for (service, names) in [
        (
            "set_temperature",
            ["temperature", "target_temp_high", "target_temp_low"].as_slice(),
        ),
        ("set_preset_mode", &["preset_mode"]),
        ("set_swing_mode", &["swing_mode"]),
        ("set_swing_horizontal_mode", &["swing_horizontal_mode"]),
        ("set_fan_mode", &["fan_mode"]),
        ("set_humidity", &["humidity"]),
    ] {
        let data = wanted.some(names);
        if !data.is_empty() {
            calls.push((service, data));
        }
    }
    calls
}

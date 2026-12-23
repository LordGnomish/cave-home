// SPDX-License-Identifier: Apache-2.0
//! What a device behind the box is in the home: a cover, a button for the
//! position somebody has saved, and what its sensors say.
//!
//! Names, classes and units are those of the integration `overkiz` of Home
//! Assistant (Apache-2.0, release 2026.5.2: `cover.py`, `button.py`,
//! `sensor.py`, `binary_sensor.py`).

use super::kinds::{Axis, Kind, Step};
use super::said::{Device, number};
use crate::shown::{Thing, UNKNOWN, attributes};
use crate::{DeviceClass, Position};
use cave_home_core::DeviceInfo;
use cave_home_hub::command::Cover;
use cave_home_hub::feature::cover as can;
use cave_home_hub::{Command, Control, ControlError};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The name of these devices in the home, as in Home Assistant.
pub const PLATFORM: &str = "overkiz";

/// Parts of the box itself, which are nothing for a home (`const.py`).
const IGNORED: [&str; 2] = ["ProtocolGateway", "Pod"];

/// Positions that are none: the one that somebody has saved, and one that
/// nobody knows.
const SAVED: u8 = 108;
const NOBODY_KNOWS: u8 = 124;

/// What the household says of one device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wish {
    /// What it is called in the home.
    pub name: Option<String>,
    /// What it moves, for a motor of which the box does not know that. What the
    /// box calls a garage door or a gate stays one. A motor that only knows up
    /// and down is turned round for an awning, which comes in with "up".
    pub class: Option<DeviceClass>,
}

/// Which way something moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Opening,
    Closing,
}

/// What somebody wants of a device, in the words of the box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub command: &'static str,
    pub parameters: Vec<Value>,
    /// Which way it goes then, as far as that is known.
    pub way: Option<Way>,
    /// Where it is then, from 0 for closed to 100, if it goes somewhere.
    pub goal: Option<u8>,
    /// Which part of the device it is for.
    pub part: Part,
}

/// The part of a device that an order is for. A blind with slats has two, and one
/// motor for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The blind itself, and where it is then in the words of the box.
    Whole(Option<u8>),
    /// Its slats, the same.
    Slats(Option<u8>),
    /// Whatever it does at the moment: a stop, or a position with everything.
    All,
}

/// What is known about a device besides what it says itself.
#[derive(Debug, Clone, Default)]
pub struct Beside {
    pub wish: Wish,
    pub room: Option<String>,
    /// Which way the box moves it at the moment, because of the home.
    pub way: Option<Way>,
    /// Why the last order came to nothing.
    pub problem: Option<String>,
    /// When its button was pressed last.
    pub pressed: Option<String>,
}

/// What a sensor says, by the name of its state.
struct Sensor {
    state: &'static str,
    name: &'static str,
    /// Its `device_class`.
    class: Option<&'static str>,
    says: Says,
    /// Whether it says something of the sensor itself, and not of what that
    /// measures: it counts also when the sensor is dead.
    is_about_itself: bool,
}

enum Says {
    /// A number with a unit and with so many digits behind the point.
    Number(&'static str, u8),
    /// One of these words.
    Word(&'static [&'static str]),
    /// Whether it is this word.
    Is(&'static str),
}

const fn measures(
    state: &'static str,
    name: &'static str,
    class: &'static str,
    unit: &'static str,
) -> Sensor {
    Sensor {
        state,
        name,
        class: Some(class),
        says: Says::Number(unit, 2),
        is_about_itself: false,
    }
}

const fn notices(
    state: &'static str,
    name: &'static str,
    class: Option<&'static str>,
    word: &'static str,
) -> Sensor {
    Sensor {
        state,
        name,
        class,
        says: Says::Is(word),
        is_about_itself: false,
    }
}

const fn itself(
    state: &'static str,
    name: &'static str,
    class: &'static str,
    says: Says,
) -> Sensor {
    Sensor {
        state,
        name,
        class: Some(class),
        says,
        is_about_itself: true,
    }
}

const DEFECT: &str = "core:SensorDefectState";

const SENSORS: [Sensor; 18] = [
    measures("core:WindSpeedState", "Wind speed", "wind_speed", "m/s"),
    measures("core:SunEnergyState", "Sun energy", "power", "W"),
    measures("core:LuminanceState", "Luminance", "illuminance", "lx"),
    measures("core:TemperatureState", "Temperature", "temperature", "°C"),
    measures(
        "core:RelativeHumidityState",
        "Relative humidity",
        "humidity",
        "%",
    ),
    notices("core:RainState", "Rain", None, "detected"),
    notices("core:SmokeState", "Smoke", Some("smoke"), "detected"),
    notices(
        "core:WaterDetectionState",
        "Water",
        Some("moisture"),
        "detected",
    ),
    notices(
        "core:OccupancyState",
        "Occupancy",
        Some("occupancy"),
        "personInside",
    ),
    notices(
        "core:VibrationState",
        "Vibration",
        Some("vibration"),
        "detected",
    ),
    notices("core:ContactState", "Contact", Some("door"), "open"),
    itself(
        "core:BatteryLevelState",
        "Battery level",
        "battery",
        Says::Number("%", 0),
    ),
    itself(
        "core:BatteryState",
        "Battery",
        "enum",
        Says::Word(&["full", "normal", "medium", "low", "verylow"]),
    ),
    itself(
        "core:BatteryDiscreteLevelState",
        "Battery",
        "enum",
        Says::Word(&["good", "medium", "low", "critical"]),
    ),
    itself(
        "core:RSSILevelState",
        "RSSI level",
        "signal_strength",
        Says::Number("dB", 0),
    ),
    itself(
        "core:DiscreteRSSILevelState",
        "Discrete RSSI level",
        "enum",
        Says::Word(&["verylow", "low", "normal", "good"]),
    ),
    itself(
        DEFECT,
        "Sensor defect",
        "enum",
        Says::Word(&["dead", "low_battery", "maintenance_required", "no_defect"]),
    ),
    itself(
        "core:PriorityLockTimerState",
        "Priority lock timer",
        "duration",
        Says::Number("s", 0),
    ),
];

/// The units a box measures in (`OVERKIZ_UNIT_TO_HA`, `const.py`), for the
/// classes above.
const UNITS: [(&str, &str, &str); 2] = [
    ("core:TemperatureInKelvin", "temperature", "K"),
    ("core:ElectricalPowerInKW", "power", "kW"),
];

/// Everything that `device` is in the home. `control` is the way to it.
pub fn things(device: &Device, beside: &Beside, control: &Arc<dyn Control>) -> Vec<Thing> {
    if IGNORED.contains(&device.class.as_str()) || IGNORED.contains(&device.widget.as_str()) {
        return Vec::new();
    }
    let label = beside.wish.name.as_ref().unwrap_or(&device.label);
    let info = about(device, label, beside.room.clone());
    let is_there = device.is_there();
    let thing = |domain, key: &str, name: &str, state: Option<String>, shown: Value| Thing {
        domain,
        unique_id: if key.is_empty() {
            device.url.clone()
        } else {
            format!("{}-{key}", device.url)
        },
        name: if name.is_empty() {
            label.clone()
        } else {
            format!("{label} {name}")
        },
        device: info.clone(),
        state: state.filter(|_| is_there),
        attributes: attributes(shown),
        control: None,
    };
    let mut things = Vec::new();
    if let Some(kind) = &Kind::wished(device, beside.wish.class) {
        let (state, shown) = cover(device, kind, beside);
        things.push(Thing {
            control: Some(control.clone()),
            ..thing("cover", "", "", Some(state), shown)
        });
        if says_how_it_is(device) {
            let state = if beside.problem.is_some() {
                "on"
            } else {
                "off"
            };
            let shown = json!({ "device_class": "problem", "reason": beside.problem });
            things.push(thing(
                "binary_sensor",
                "problem",
                "Problem",
                Some(state.to_owned()),
                shown,
            ));
        }
    }
    if let Some((command, _)) = saved(device) {
        let state = beside.pressed.clone().unwrap_or_else(|| UNKNOWN.to_owned());
        things.push(Thing {
            control: Some(control.clone()),
            ..thing("button", command, "My position", Some(state), json!({}))
        });
    }
    let is_dead = device.word(DEFECT) == Some("dead");
    for sensor in SENSORS.iter().filter(|sensor| device.has(sensor.state)) {
        let domain = match sensor.says {
            Says::Is(_) => "binary_sensor",
            _ => "sensor",
        };
        let (state, shown) = reading(device, sensor);
        let state = state.unwrap_or_else(|| UNKNOWN.to_owned());
        // A sensor that has died keeps what it said last, and that is no wind.
        let state = (sensor.is_about_itself || !is_dead).then_some(state);
        things.push(thing(domain, sensor.state, sensor.name, state, shown));
    }
    things
}

/// Whether it says anything about itself, as those with io-homecontrol do. One
/// with RTS takes orders and never answers.
fn says_how_it_is(device: &Device) -> bool {
    device.protocol() != "rts" && !device.states.is_empty()
}

fn about(device: &Device, label: &str, room: Option<String>) -> DeviceInfo {
    let id = (PLATFORM.to_owned(), device.base().to_owned());
    if device.is_a_part() {
        // The first part says what the device is.
        return DeviceInfo {
            identifiers: vec![id],
            ..DeviceInfo::default()
        };
    }
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let state = |name: &str| text(device.states.get(name));
    let attribute = |name: &str| text(device.attributes.get(name));
    DeviceInfo {
        identifiers: vec![id],
        manufacturer: attribute("core:Manufacturer")
            .or_else(|| state("core:ManufacturerNameState"))
            .or_else(|| Some("Somfy".to_owned())),
        model: [
            "core:ModelState",
            "core:ProductModelNameState",
            "io:ModelState",
        ]
        .into_iter()
        .find_map(state)
        .or_else(|| Some(device.class.clone())),
        name: Some(label.to_owned()),
        sw_version: attribute("core:FirmwareRevision"),
        suggested_area: room,
        ..DeviceInfo::default()
    }
}

/// What a sensor says and how it is shown, `None` if it has not said anything
/// that can be read.
fn reading(device: &Device, sensor: &Sensor) -> (Option<String>, Value) {
    let said = device.states.get(sensor.state);
    match &sensor.says {
        Says::Number(unit, digits) => {
            let scale = 10_f64.powi(i32::from(*digits));
            let value = said.and_then(number);
            // Without a zero that has a sign.
            let value = value.map(|value| (value * scale).round() / scale + 0.0);
            let measured = [
                format!("{}MeasuredValueType", sensor.state),
                "core:MeasuredValueType".to_owned(),
            ];
            let measured = measured.iter().find_map(|name| {
                let word = device.attributes.get(name)?.as_str()?;
                UNITS.iter().find(|(one, ..)| *one == word)
            });
            let mut shown = (sensor.class, *unit);
            // The unit of a device is that of its main sensor, and not of the
            // others it has.
            if let Some((_, class, unit)) = measured {
                if sensor.class == Some(class) {
                    shown.1 = unit;
                }
            }
            let shown = json!({
                "device_class": shown.0,
                "unit_of_measurement": shown.1,
                "state_class": (sensor.class != Some("duration")).then_some("measurement"),
            });
            (value.map(|value| value.to_string()), shown)
        }
        Says::Word(words) => {
            let word = said.and_then(Value::as_str).map(snake);
            let word = word.filter(|word| words.contains(&word.as_str()));
            let shown = json!({ "device_class": sensor.class, "options": words });
            (word, shown)
        }
        Says::Is(word) => {
            let is_so = said.and_then(Value::as_str).map(|said| said == *word);
            let state = is_so.map(|is_so| if is_so { "on" } else { "off" }.to_owned());
            (state, json!({ "device_class": sensor.class }))
        }
    }
}

/// `lowBattery` as `low_battery`.
fn snake(word: &str) -> String {
    let mut text = String::new();
    for letter in word.chars() {
        if letter.is_uppercase() && !text.is_empty() {
            text.push('_');
        }
        text.extend(letter.to_lowercase());
    }
    text
}

/// Where `axis` is, `None` if the device does not know.
fn place(device: &Device, axis: &Axis) -> Option<u8> {
    let read = |state| device.number(state).and_then(byte);
    let mut place = read(axis.state)?;
    if place == SAVED {
        place = read("core:Memorized1PositionState")?;
    }
    if place == NOBODY_KNOWS {
        place = read("core:TargetClosureState")?;
    }
    let place = Position::new(place).ok()?;
    Some(axis.turned(place.percent()))
}

/// `value` as a whole number, if it is one that fits.
fn byte(value: f64) -> Option<u8> {
    (0..=u8::MAX).find(|byte| (f64::from(*byte) - value).abs() < 0.5)
}

/// The state and the attributes of a cover.
fn cover(device: &Device, kind: &Kind, beside: &Beside) -> (String, Value) {
    let position = kind.place.as_ref().and_then(|axis| place(device, axis));
    let slats = kind.slats.as_ref();
    let tilt = slats.and_then(|slats| place(device, slats.place.as_ref()?));
    let said = kind.closed.and_then(|state| device.word(state));
    let is_closed = match said {
        Some("unknown") => None,
        Some(word) => Some(word == "closed"),
        None => position.or(tilt).map(|place| place == 0),
    };
    let state = match beside.way.or_else(|| moves(device, kind)) {
        Some(Way::Opening) => "opening",
        Some(Way::Closing) => "closing",
        None => match is_closed {
            Some(true) => "closed",
            Some(false) => "open",
            None => UNKNOWN,
        },
    };
    let shown = json!({
        "device_class": kind.class.word(),
        "supported_features": features(device, kind),
        "is_closed": is_closed,
        "current_position": position,
        "current_tilt_position": tilt,
        "assumed_state": (!says_how_it_is(device)).then_some(true),
    });
    (state.to_owned(), shown)
}

/// Whether `device`, which is a `wish` for the household, is at the `goal` of an
/// order.
pub fn is_at(device: &Device, wish: Option<DeviceClass>, goal: u8) -> bool {
    let Some(kind) = Kind::wished(device, wish) else {
        return false;
    };
    let position = kind.place.as_ref().and_then(|axis| place(device, axis));
    let said = kind.closed.and_then(|state| device.word(state));
    let by_word = match goal {
        0 => said == Some("closed"),
        100 => said == Some("open"),
        _ => false,
    };
    // A motor is content when it is nearly there.
    position.map_or(by_word, |position| position.abs_diff(goal) <= 1)
}

/// Which way it moves, as it says itself (`moving_offset` in `cover.py`).
fn moves(device: &Device, kind: &Kind) -> Option<Way> {
    if !device.is_true("core:MovingState") {
        return None;
    }
    let axis = kind.place.as_ref();
    let now = device.number(axis.map_or("core:ClosureState", |axis| axis.state))?;
    let then = device.number("core:TargetClosureState")?;
    let is_inverted = axis.is_none_or(|axis| axis.is_inverted);
    // Both are whole numbers.
    if (now - then).abs() < 0.5 {
        None
    } else if (now > then) == is_inverted {
        Some(Way::Opening)
    } else {
        Some(Way::Closing)
    }
}

fn features(device: &Device, kind: &Kind) -> u32 {
    let mut features = 0;
    let mut add = |command: &str, feature: u32| {
        if device.can(command) {
            features |= feature;
        }
    };
    add(kind.open, can::OPEN);
    add(kind.close, can::CLOSE);
    add("stop", can::STOP);
    if let Some(axis) = &kind.place {
        add(axis.set, can::SET_POSITION);
    }
    if let Some(slats) = &kind.slats {
        if let Some((command, _)) = slats.open {
            add(command, can::OPEN_TILT);
        }
        if let Some((command, _)) = slats.close {
            add(command, can::CLOSE_TILT);
        }
        if let Some(axis) = &slats.place {
            add(axis.set, can::SET_TILT_POSITION);
        }
        add("stop", can::STOP_TILT);
    }
    features
}

/// The command for the position that somebody has saved. A few blinds know
/// several, and it is the first of them.
fn saved(device: &Device) -> Option<(&'static str, Vec<Value>)> {
    let commands = [("my", Vec::new()), ("goToAlias", vec![json!("1")])];
    commands
        .into_iter()
        .find(|(command, _)| device.can(command))
}

/// `command` in the words of the box.
///
/// # Errors
/// `device`, which is a `wish` for the household, cannot do that.
pub fn order(
    device: &Device,
    wish: Option<DeviceClass>,
    command: &Command,
) -> Result<Order, ControlError> {
    let plain = |step: Option<Step>, way: Option<Way>| {
        let (command, parameters) = step?;
        Some(Order {
            command,
            parameters: parameters.iter().map(|one| json!(one)).collect(),
            way,
            goal: None,
            part: Part::All,
        })
    };
    let to = |axis: Option<&Axis>, percent: u8| {
        let axis = axis?;
        let way = place(device, axis).and_then(|now| match percent.cmp(&now) {
            std::cmp::Ordering::Less => Some(Way::Closing),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(Way::Opening),
        });
        Some(Order {
            command: axis.set,
            parameters: vec![json!(axis.turned(percent))],
            way,
            goal: None,
            part: Part::All,
        })
    };
    let goes_to = |goal: u8, order: Option<Order>| {
        let goal = Some(goal);
        order.map(|order| Order { goal, ..order })
    };
    let for_part = |part: Part, order: Option<Order>| order.map(|order| Order { part, ..order });
    let order = match (command, &Kind::wished(device, wish)) {
        (Command::Press, _) => saved(device).map(|(command, parameters)| Order {
            command,
            parameters,
            way: None,
            goal: None,
            part: Part::All,
        }),
        (Command::Cover(command), Some(kind)) => {
            let slats = kind.slats.as_ref();
            let raw = |goal: u8| kind.place.as_ref().map(|axis| axis.turned(goal));
            let whole = |goal: u8, order| for_part(Part::Whole(raw(goal)), goes_to(goal, order));
            match command {
                Cover::Open => whole(100, plain(Some((kind.open, &[])), Some(Way::Opening))),
                Cover::Close => whole(0, plain(Some((kind.close, &[])), Some(Way::Closing))),
                Cover::Stop | Cover::StopTilt => plain(Some(("stop", &[])), None),
                Cover::Position(percent) => {
                    let percent = percent.get();
                    whole(percent, to(kind.place.as_ref(), percent))
                }
                Cover::OpenTilt => {
                    let order = plain(slats.and_then(|one| one.open), Some(Way::Opening));
                    for_part(Part::Slats(None), order)
                }
                Cover::CloseTilt => {
                    let order = plain(slats.and_then(|one| one.close), Some(Way::Closing));
                    for_part(Part::Slats(None), order)
                }
                Cover::TiltPosition(percent) => {
                    let axis = slats.and_then(|one| one.place.as_ref());
                    let raw = axis.map(|axis| axis.turned(percent.get()));
                    for_part(Part::Slats(raw), to(axis, percent.get()))
                }
            }
        }
        _ => None,
    };
    let order = order.filter(|order| device.can(order.command));
    let mut order = order.ok_or(ControlError::NotSupported)?;
    let takes = device.commands.get(order.command).copied();
    let is_open = takes == u64::try_from(order.parameters.len() + 1).ok();
    if device.protocol() == "rts" && is_open {
        // The last one is how long the box waits, and it is done at once.
        // Without that it is half a minute, in which the motor gets no other
        // order.
        order.parameters.push(json!(0));
    }
    Ok(order)
}

/// The command that moves a blind and its slats at once.
const BOTH: &str = "setClosureAndOrientation";

/// An order that brings `device` and its slats to where they are to be at once,
/// in the words of the box. `None` if it has no such command, or the words are
/// not about the same two things.
pub fn both(device: &Device, whole: u8, slats: u8, way: Option<Way>) -> Option<Order> {
    let kind = Kind::wished(device, None)?;
    let is_plain = kind.place.is_some_and(|axis| axis.set == "setClosure")
        && kind
            .slats
            .and_then(|slats| slats.place)
            .is_some_and(|axis| axis.set == "setOrientation");
    (is_plain && device.can(BOTH)).then(|| Order {
        command: BOTH,
        parameters: vec![json!(whole), json!(slats)],
        way,
        goal: kind.place.map(|axis| axis.turned(whole)),
        part: Part::Whole(Some(whole)),
    })
}

/// Those in the wishes of the household that no device answers to, by the names
/// they were given in the app.
pub fn unknown_wishes(wishes: &BTreeMap<String, Wish>, devices: &[Device]) -> Vec<String> {
    let is_there = |name: &str| {
        devices
            .iter()
            .any(|one| one.label == name || one.url == name)
    };
    let names = wishes.keys().filter(|name| !is_there(name));
    names.cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::somfy::said::Setup;

    #[test]
    fn a_device_is_asked_for_nothing_it_does_not_know() -> Result<(), &'static str> {
        let said = json!({ "devices": [{
            "deviceURL": "io://1234-1234-1234/1", "label": "Gate",
            "definition": { "uiClass": "Gate", "commands": [{ "commandName": "open" }] },
        }]});
        let setup = Setup::read(&said).ok_or("no setup")?;
        let gate = setup.devices.first().ok_or("no gate")?;
        let opens = order(gate, None, &Command::Cover(Cover::Open)).map(|order| order.command);
        assert_eq!(opens, Ok("open"));
        for command in [
            Command::Cover(Cover::Close),
            Command::Cover(Cover::Stop),
            Command::Cover(Cover::OpenTilt),
            Command::Press,
            Command::ON,
        ] {
            let refused = order(gate, None, &command);
            assert_eq!(refused, Err(ControlError::NotSupported), "{command:?}");
        }
        Ok(())
    }
}

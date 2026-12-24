// SPDX-License-Identifier: Apache-2.0
//! What a device behind the box is in the home: a cover, a button for the
//! position somebody has saved, and what its sensors say.
//!
//! Names, classes and units are those of the integration `overkiz` of Home
//! Assistant (Apache-2.0: `cover.py`, `button.py`,
//! `sensor.py`, `binary_sensor.py`).

use super::kinds::{Axis, Kind, ONE_BUTTON, STEPS, Step, has_only_slats};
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

/// Where a device is to go. It keeps saying that when it has not got there.
const TARGET: &str = "core:TargetClosureState";

/// What the household says of one device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wish {
    /// What it is called in the home.
    pub name: Option<String>,
    /// What it moves, for a motor of which the box does not know that. What the
    /// box calls a garage door or a gate stays one. A motor that only knows up
    /// and down is turned round for an awning, which comes in with "up".
    pub class: Option<DeviceClass>,
    /// Whether the home may press the button of a door or a gate that has only
    /// one. It opens, stops and closes in turn, and nobody knows what is next.
    pub one_button: bool,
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
    /// Whether it ends a movement.
    pub is_stop: bool,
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
    /// When its buttons were pressed last.
    pub pressed: BTreeMap<String, String>,
}

/// A button for something that a device does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    /// What tells it from the others of the device.
    pub key: String,
    name: String,
    pub command: &'static str,
    pub parameters: Vec<Value>,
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
    /// The only class of devices for which it says that. Others say it of
    /// something else.
    only: Option<&'static str>,
}

enum Says {
    /// A number with a unit and with so many digits behind the point.
    Number(&'static str, u8),
    /// One of these words.
    Word(&'static [&'static str]),
    /// Whatever word it is.
    Anything,
    /// Whether it is this word.
    Is(&'static str),
    /// Whether it is so.
    IsSo,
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
        only: None,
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
        only: None,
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
        only: None,
    }
}

const DEFECT: &str = "core:SensorDefectState";

const SENSORS: [Sensor; 23] = [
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
    // An awning says this as well, and is no window.
    Sensor {
        only: Some("ContactSensor"),
        ..notices("core:OpenClosedState", "", Some("window"), "open")
    },
    Sensor {
        says: Says::IsSo,
        ..notices("core:TiltedState", "Tilt", None, "")
    },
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
    // Some smoke detectors have one battery for the radio and one for the rest.
    itself(
        "io:MaintenanceRadioPartBatteryState",
        "Radio battery",
        "enum",
        Says::Word(&["low", "normal"]),
    ),
    itself(
        "io:MaintenanceSensorPartBatteryState",
        "Sensor battery",
        "enum",
        Says::Word(&["absence", "low", "normal"]),
    ),
    Sensor {
        class: None,
        ..itself("core:ErrorCodeState", "Error code", "", Says::Anything)
    },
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

/// Everything that `device` is in the home. `control` makes the way to it, or to
/// one of its buttons.
pub fn things(
    device: &Device,
    beside: &Beside,
    control: impl Fn(Option<Button>) -> Arc<dyn Control>,
) -> Vec<Thing> {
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
    if let Some(kind) = &Kind::wished(device, &beside.wish) {
        let (state, shown) = cover(device, kind, beside);
        things.push(Thing {
            control: Some(control(None)),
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
    for button in buttons(device) {
        let pressed = beside.pressed.get(&button.key).cloned();
        let state = pressed.unwrap_or_else(|| UNKNOWN.to_owned());
        let shown = thing("button", &button.key, &button.name, Some(state), json!({}));
        things.push(Thing {
            control: Some(control(Some(button))),
            ..shown
        });
    }
    let is_dead = device.word(DEFECT) == Some("dead");
    let is_its = |sensor: &&Sensor| {
        device.has(sensor.state) && sensor.only.is_none_or(|class| class == device.class)
    };
    for sensor in SENSORS.iter().filter(is_its) {
        let domain = match sensor.says {
            Says::Is(_) | Says::IsSo => "binary_sensor",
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
        Says::Anything => {
            let word = said.map(|said| {
                said.as_str()
                    .map_or_else(|| said.to_string(), str::to_owned)
            });
            (word.filter(|word| !word.is_empty()), json!({}))
        }
        Says::IsSo => {
            let state = said.map(|_| device.is_true(sensor.state));
            let state = state.map(|is_so| if is_so { "on" } else { "off" }.to_owned());
            (state, json!({ "device_class": sensor.class }))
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

/// Whether `device` says where `axis` is, and not only where it is to go.
fn knows(device: &Device, axis: &Axis) -> bool {
    axis.state != TARGET && device.number(axis.state).and_then(byte) != Some(NOBODY_KNOWS)
}

/// Where `axis` is, or is to go if the device knows no more than that. `None` if
/// it does not know that either.
fn place(device: &Device, axis: &Axis) -> Option<u8> {
    let read = |state| device.number(state).and_then(byte);
    let mut place = read(axis.state)?;
    if place == SAVED {
        place = read("core:Memorized1PositionState")?;
    }
    if place == NOBODY_KNOWS {
        place = read(TARGET)?;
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
    // A door that was to close and has stopped on its way is not closed.
    let axis = kind.place.as_ref();
    let axis = axis.filter(|axis| !kind.class.is_a_way_in() || knows(device, axis));
    let position = axis.and_then(|axis| place(device, axis));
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
        "supported_speeds": speeds(device, kind),
        "assumed_state": (!says_how_it_is(device)).then_some(true),
    });
    (state.to_owned(), shown)
}

/// Whether `device`, for which the household has this `wish`, is at the `goal` of an
/// order.
pub fn is_at(device: &Device, wish: &Wish, goal: u8) -> bool {
    let Some(kind) = Kind::wished(device, wish) else {
        return false;
    };
    let axis = kind.place.as_ref().filter(|axis| knows(device, axis));
    let position = axis.and_then(|axis| place(device, axis));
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
    let then = device.number(TARGET)?;
    if now > 100.0 {
        // It is none.
        return None;
    }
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

/// As in `OverkizCover.__init__`: what stops goes with what opens.
fn features(device: &Device, kind: &Kind) -> u32 {
    if !kind.moves {
        return 0;
    }
    let has = |command: Option<&str>, feature: u32| {
        if command.is_some_and(|command| device.can(command)) {
            feature
        } else {
            0
        }
    };
    let slats = kind.slats.as_ref();
    let opens = slats.and_then(|slats| slats.open).map(|step| step.0);
    let closes = slats.and_then(|slats| slats.close).map(|step| step.0);
    let turns = slats.and_then(|slats| slats.place).map(|axis| axis.set);
    let mut features = has(Some(kind.open), can::OPEN)
        | has(Some(kind.close), can::CLOSE)
        | has(kind.place.map(|axis| axis.set), can::SET_POSITION)
        | has(opens, can::OPEN_TILT)
        | has(closes, can::CLOSE_TILT)
        | has(turns, can::SET_TILT_POSITION);
    if speeds(device, kind).is_some() {
        features |= can::SPEED;
    }
    if kind.open == ONE_BUTTON {
        // The same button.
        features |= has(Some(ONE_BUTTON), can::STOP);
    }
    if features & can::OPEN != 0 {
        features |= has(Some("stop"), can::STOP);
    }
    if features & can::OPEN_TILT != 0 {
        features |= has(Some("stop"), can::STOP_TILT);
    }
    features
}

/// The names of the positions that a box knows by their kinds (`strings.json`).
const SAVED_POSITIONS: [(&str, &str); 4] = [
    ("favorite1", "My position"),
    ("ventilation", "Ventilation position"),
    ("partial", "Partial position"),
    ("pedestrian", "Pedestrian position"),
];

/// The command for one of several saved positions.
const GO_TO: &str = "goToAlias";

/// The buttons of `device` (`button.py`): one for each position that somebody
/// has saved, and the steps of slats that have nothing else.
fn buttons(device: &Device) -> Vec<Button> {
    let mut buttons = Vec::new();
    if device.can("my") {
        buttons.push(Button {
            key: "my".to_owned(),
            name: "My position".to_owned(),
            command: "my",
            parameters: Vec::new(),
        });
    }
    if device.can(GO_TO) {
        buttons.extend(saved_positions(device).into_iter().map(|(kind, id)| {
            let known = SAVED_POSITIONS.iter().find(|(one, _)| *one == kind);
            let name = known.map_or_else(
                || {
                    let mut letters = kind.chars();
                    let first = letters.next().map(|one| one.to_ascii_uppercase());
                    let word: String = first.into_iter().chain(letters).collect();
                    format!("{word} position")
                },
                |(_, name)| (*name).to_owned(),
            );
            Button {
                key: format!("{GO_TO}_{kind}"),
                name,
                command: GO_TO,
                parameters: vec![json!(id)],
            }
        }));
    }
    if has_only_slats(device) {
        let steps = STEPS.iter().filter(|(command, ..)| device.can(command));
        buttons.extend(steps.map(|(command, name, parameters)| Button {
            key: (*command).to_owned(),
            name: (*name).to_owned(),
            command,
            parameters: parameters.iter().map(|one| json!(one)).collect(),
        }));
    }
    buttons
}

/// The saved positions of `device`, one for each kind with its number: of several
/// the one that does most (`get_most_featured_aliases` in `pyoverkiz`).
fn saved_positions(device: &Device) -> BTreeMap<String, String> {
    let said = device.attributes.get("core:SupportedAliases");
    let said = said.and_then(Value::as_array).into_iter().flatten();
    let mut most: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for one in said {
        let text = |name: &str| match &one[name] {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        };
        let (Some(kind), Some(id)) = (text("type"), text("id")) else {
            continue;
        };
        let is_plain = |kind: &str| {
            let is_a_word = kind.bytes().all(|byte| byte.is_ascii_alphanumeric());
            is_a_word && (1..=40).contains(&kind.len())
        };
        let does = one["features"].as_array().map_or(0, Vec::len);
        let is_more = most.get(&kind).is_none_or(|(before, _)| does > *before);
        if is_plain(&kind) && is_more {
            most.insert(kind, (does, id));
        }
    }
    most.into_iter().map(|(kind, (_, id))| (kind, id)).collect()
}

/// What the box is told when somebody presses `button`.
///
/// # Errors
/// `device` cannot do that.
pub fn press(device: &Device, button: &Button) -> Result<Order, ControlError> {
    let order = Order {
        command: button.command,
        parameters: button.parameters.clone(),
        way: None,
        goal: None,
        part: Part::All,
        is_stop: false,
    };
    ready(device, Some(order))
}

/// Which way `device` goes when somebody else has the box do `command`.
pub fn way_of(device: &Device, wish: &Wish, command: &str) -> Option<Way> {
    let kind = Kind::wished(device, wish)?;
    let is = |step: Option<Step>| step.is_some_and(|(one, _)| one == command);
    if command == ONE_BUTTON {
        None
    } else if command == kind.open || is(kind.slats.and_then(|slats| slats.open)) {
        Some(Way::Opening)
    } else if command == kind.close || is(kind.slats.and_then(|slats| slats.close)) {
        Some(Way::Closing)
    } else {
        None
    }
}

/// `command` in the words of the box.
///
/// # Errors
/// `device`, for which the household has this `wish`, cannot do that.
pub fn order(device: &Device, wish: &Wish, command: &Command) -> Result<Order, ControlError> {
    let as_usual;
    let command = match command {
        Command::CoverAtSpeed(to, speed) if speed == SLOW.0 => return slowly(device, wish, *to),
        // It is as fast as it can by itself.
        Command::CoverAtSpeed(to, _) => {
            as_usual = Command::Cover(*to);
            &as_usual
        }
        command => command,
    };
    let plain = |step: Option<Step>, way: Option<Way>| {
        let (command, parameters) = step?;
        Some(Order {
            command,
            parameters: parameters.iter().map(|one| json!(one)).collect(),
            way,
            goal: None,
            part: Part::All,
            is_stop: false,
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
            is_stop: false,
        })
    };
    let goes_to = |goal: u8, order: Option<Order>| {
        let goal = Some(goal);
        order.map(|order| Order { goal, ..order })
    };
    let for_part = |part: Part, order: Option<Order>| order.map(|order| Order { part, ..order });
    let order = match (command, &Kind::wished(device, wish)) {
        (Command::Cover(command), Some(kind)) if kind.moves => {
            let slats = kind.slats.as_ref();
            let raw = |goal: u8| kind.place.as_ref().map(|axis| axis.turned(goal));
            if kind.open == ONE_BUTTON {
                // Nobody knows which way it goes. While it goes, the button stops
                // it.
                let is_stop = matches!(command, Cover::Stop);
                let does = is_stop || matches!(command, Cover::Open | Cover::Close);
                let press = plain(does.then_some((ONE_BUTTON, &[])), None);
                return ready(device, press.map(|press| Order { is_stop, ..press }));
            }
            let whole = |goal: u8, order| for_part(Part::Whole(raw(goal)), goes_to(goal, order));
            match command {
                Cover::Open => whole(100, plain(Some((kind.open, &[])), Some(Way::Opening))),
                Cover::Close => whole(0, plain(Some((kind.close, &[])), Some(Way::Closing))),
                Cover::Stop | Cover::StopTilt => {
                    let stop = plain(Some(("stop", &[])), None);
                    stop.map(|stop| Order {
                        is_stop: true,
                        ..stop
                    })
                }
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
    ready(device, order)
}

/// `order` as `device` takes it.
fn ready(device: &Device, order: Option<Order>) -> Result<Order, ControlError> {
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

/// The command that moves something as slowly as it can, and how that is said.
const SLOWLY: &str = "setClosureAndLinearSpeed";
const SLOW: (&str, &str) = ("slow", "lowspeed");

/// The speeds of `device`, `None` if it has only one.
fn speeds(device: &Device, kind: &Kind) -> Option<[&'static str; 2]> {
    let takes_closure = kind.place.is_some_and(|axis| axis.set == "setClosure");
    (kind.moves && takes_closure && device.can(SLOWLY)).then_some(["fast", SLOW.0])
}

/// The order that brings `device` slowly where `command` says.
///
/// # Errors
/// It cannot do that.
fn slowly(device: &Device, wish: &Wish, command: Cover) -> Result<Order, ControlError> {
    let goal = match command {
        Cover::Open => 100,
        Cover::Close => 0,
        Cover::Position(percent) => percent.get(),
        _ => return Err(ControlError::NotSupported),
    };
    let kind = Kind::wished(device, wish).filter(|kind| speeds(device, kind).is_some());
    let axis = kind.and_then(|kind| kind.place);
    let closure = axis.ok_or(ControlError::NotSupported)?.turned(goal);
    let usual = order(device, wish, &Command::Cover(command))?;
    let order = Order {
        command: SLOWLY,
        parameters: vec![json!(closure), json!(SLOW.1)],
        ..usual
    };
    ready(device, Some(order))
}

/// The command that moves a blind and its slats at once.
const BOTH: &str = "setClosureAndOrientation";

/// An order that brings `device` and its slats to where they are to be at once,
/// in the words of the box. `None` if it has no such command, or the words are
/// not about the same two things.
pub fn both(device: &Device, whole: u8, slats: u8, way: Option<Way>) -> Option<Order> {
    let kind = Kind::wished(device, &Wish::default())?;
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
        is_stop: false,
    })
}

/// The order for a position and for slats at the same time.
///
/// # Errors
/// `device` cannot do that.
pub fn position_and_slats(
    device: &Device,
    wish: &Wish,
    whole: u8,
    slats: u8,
) -> Result<Order, ControlError> {
    let kind = Kind::wished(device, wish);
    let axes = kind.and_then(|kind| Some((kind.place?, kind.slats?.place?)));
    let order =
        axes.and_then(|(place, turn)| both(device, place.turned(whole), turn.turned(slats), None));
    let why = "it cannot move and turn its slats at once";
    order.ok_or_else(|| ControlError::Unsuitable(why.to_owned()))
}

/// Whether `device` moves something, and the box does not say yet what it can be
/// asked for.
pub fn is_mute(device: &Device, wish: &Wish) -> bool {
    device.commands.is_empty() && (wish.class.is_some() || Kind::wished(device, wish).is_some())
}

/// Whether `device` waits for a word of the household before anybody moves it.
pub fn waits_for_a_word(device: &Device, wish: &Wish) -> bool {
    Kind::wished(device, wish).is_some_and(|kind| !kind.moves)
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
        let opens =
            order(gate, &Wish::default(), &Command::Cover(Cover::Open)).map(|order| order.command);
        assert_eq!(opens, Ok("open"));
        for command in [
            Command::Cover(Cover::Close),
            Command::Cover(Cover::Stop),
            Command::Cover(Cover::OpenTilt),
            Command::Press,
            Command::ON,
        ] {
            let refused = order(gate, &Wish::default(), &command);
            assert_eq!(refused, Err(ControlError::NotSupported), "{command:?}");
        }
        Ok(())
    }
}

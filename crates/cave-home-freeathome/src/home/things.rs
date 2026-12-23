// SPDX-License-Identifier: Apache-2.0
//! What the access point knows, as things of the home: which lamps, blinds,
//! thermostats and sensors there are, how they are called, where they are and
//! how they are.
//!
//! Home Assistant has no free@home of its own. Which entities a device has,
//! their domains, classes and units are those of `local-abbfreeathome-hass`
//! (MIT, <https://github.com/kingsleyadam/local-abbfreeathome-hass>), read on
//! 2026-12-23; how such an entity looks, those of Home Assistant 2026.5.2
//! (`components/{cover,climate,light,lock,event}/__init__.py`).

use super::way::Target;
use super::words::Part;
use cave_home_free_home::{Channel, Device, Function, Lang, Pairing, SysAp};
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The device family of this adapter, and the scope of its identifiers.
pub const PLATFORM: &str = "freeathome";
const MANUFACTURER: &str = "ABB Busch-Jaeger";

/// The temperatures a thermostat takes, in degrees Celsius.
pub const LOWEST: f64 = 7.0;
pub const HIGHEST: f64 = 35.0;
/// The steps it takes them in.
const STEP: f64 = 0.5;

/// What a cover can do, as Home Assistant counts it (`CoverEntityFeature`).
const OPEN_CLOSE_STOP: u32 = 1 | 2 | 8;
const SET_POSITION: u32 = 4;
const SET_TILT_POSITION: u32 = 128;
/// A thermostat has a temperature, a way to save energy, and can be switched
/// (`ClimateEntityFeature`).
const THERMOSTAT: u32 = 1 | 16 | 128 | 256;

/// The channel is called so when nobody has given it a name.
const NO_NAMES: [&str; 2] = ["Ⓐ", "ⓑ"];

/// Where something is: the number of the floor, and that of the room.
pub type Spot = (String, Option<String>);

/// Everything the access point brings into the home.
#[derive(Debug, Default)]
pub struct View {
    /// What the rooms of the home are called.
    pub rooms: BTreeMap<Spot, String>,
    pub things: Vec<Thing>,
    /// How many things nobody has put into a room or on a floor.
    pub unplaced: usize,
}

/// One entity of the home.
#[derive(Debug, Clone)]
pub struct Thing {
    pub domain: &'static str,
    pub unique_id: String,
    pub name: String,
    pub device: DeviceInfo,
    /// Where its device is, and where it is itself.
    pub device_spot: Option<Spot>,
    pub spot: Option<Spot>,
    /// Where commands for it go.
    pub target: Option<Target>,
    pub is_available: bool,
    /// `None` for a wall switch and a trigger: their state is when they were
    /// pressed last, and the access point does not know that.
    pub state: Option<String>,
    pub attributes: Attributes,
}

impl View {
    pub fn of(house: &SysAp, language: Lang) -> Self {
        let mut view = Self {
            rooms: rooms(house),
            ..Self::default()
        };
        for device in &house.devices {
            for channel in &device.channels {
                if channel.floor().is_none() && channel.room().is_none() {
                    view.unplaced += 1;
                } else {
                    view.things.extend(things(device, channel, language));
                }
            }
        }
        view
    }
}

/// What the rooms of the home are called: like the rooms of the house. A name
/// that is on two floors has its floor behind it, and what is only on a floor
/// is in a room with the name of the floor.
fn rooms(house: &SysAp) -> BTreeMap<Spot, String> {
    let mut floors_with: BTreeMap<String, BTreeSet<&String>> = BTreeMap::new();
    for (number, floor) in &house.floors {
        for name in floor.rooms.values() {
            let floors = floors_with.entry(name.to_lowercase()).or_default();
            floors.insert(number);
        }
    }
    let mut rooms = BTreeMap::new();
    for (number, floor) in &house.floors {
        rooms.insert((number.clone(), None), floor.name.clone());
        for (room, name) in &floor.rooms {
            let floors = floors_with.get(&name.to_lowercase());
            let is_alone = floors.is_none_or(|floors| floors.len() < 2);
            let name = if is_alone {
                name.clone()
            } else {
                format!("{name} ({})", floor.name)
            };
            rooms.insert((number.clone(), Some(room.clone())), name);
        }
    }
    rooms
}

fn spot(floor: Option<&str>, room: Option<&str>) -> Option<Spot> {
    Some((floor?.to_owned(), room.map(str::to_owned)))
}

/// Where `device` is: where it says, or where all of its channels are.
fn spot_of(device: &Device) -> Option<Spot> {
    let own = spot(device.floor.as_deref(), device.room.as_deref());
    own.or_else(|| {
        let channels = device.channels.iter();
        let mut spots = channels.filter_map(|channel| spot(channel.floor(), channel.room()));
        let first = spots.next()?;
        spots.all(|other| other == first).then_some(first)
    })
}

/// The name of `channel`, or that of its device.
fn name(device: &Device, channel: &Channel) -> String {
    let own = channel.name().map(str::trim);
    own.filter(|name| !NO_NAMES.contains(name))
        .or_else(|| device.display_name.as_deref().map(str::trim))
        .unwrap_or_else(|| device.serial.as_str())
        .to_owned()
}

fn attributes(value: &Value) -> Attributes {
    let fields = value.as_object().into_iter().flatten();
    fields
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// The text the channel says about itself for `pairing`.
fn said(channel: &Channel, pairing: Pairing) -> Option<&str> {
    channel.output(pairing)?.value.as_deref().map(str::trim)
}

fn flag(channel: &Channel, pairing: Pairing) -> Option<bool> {
    match said(channel, pairing)? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn number(channel: &Channel, pairing: Pairing) -> Option<f64> {
    let number: f64 = said(channel, pairing)?.parse().ok()?;
    number.is_finite().then_some(number)
}

fn percent(channel: &Channel, pairing: Pairing) -> Option<f64> {
    number(channel, pairing).filter(|part| (0.0..=100.0).contains(part))
}

/// `value` as a whole number. It is a small one, wherever this is used.
fn whole(value: f64) -> i64 {
    format!("{value:.0}").parse().unwrap_or_default()
}

fn on_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// The state and the attributes of an entity.
type Look = (Option<String>, Value);

const UNKNOWN: &str = "unknown";

fn look(state: Option<String>, attributes: Value) -> Look {
    (
        Some(state.unwrap_or_else(|| UNKNOWN.to_owned())),
        attributes,
    )
}

/// The things that `channel` of `device` is.
pub fn things(device: &Device, channel: &Channel, language: Lang) -> Vec<Thing> {
    let name = name(device, channel);
    let device_spot = spot_of(device);
    let id = format!("{}_{}", device.serial, channel.id());
    let info = DeviceInfo {
        identifiers: vec![(PLATFORM.to_owned(), device.serial.to_string())],
        manufacturer: Some(MANUFACTURER.to_owned()),
        name: device.display_name.clone().or_else(|| Some(name.clone())),
        serial_number: Some(device.serial.to_string()),
        hw_version: device.model.clone(),
        ..DeviceInfo::default()
    };
    let thing = |domain, unique_id: String, name: String, (state, shown): Look| Thing {
        domain,
        unique_id,
        name,
        device: info.clone(),
        device_spot: device_spot.clone(),
        spot: spot(channel.floor(), channel.room()),
        target: None,
        is_available: !device.is_unresponsive,
        state,
        attributes: attributes(&shown),
    };
    let target = Target::new(&device.serial, channel);
    let main = |domain, look: Look| {
        vec![Thing {
            target: Some(target.clone()),
            ..thing(domain, id.clone(), name.clone(), look)
        }]
    };
    // One of several things a sensor says, if it can say it.
    let part = |domain, pairing: Pairing, part: Part, look: &dyn Fn(Pairing) -> Look| {
        channel.output(pairing)?;
        let unique_id = format!("{id}_{:04x}", pairing.id());
        let name = part.name(&name, language);
        Some(thing(domain, unique_id, name, look(pairing)))
    };
    let alarm = |pairing, what, class: &str| {
        part("binary_sensor", pairing, what, &|pairing| {
            let state = flag(channel, pairing).map(on_off);
            look(state, json!({ "device_class": class }))
        })
    };
    let measured = |pairing, what, class: &str, unit: &str| {
        part("sensor", pairing, what, &|pairing| {
            let state = number(channel, pairing).map(|number| number.to_string());
            let shown = json!({
                "device_class": class, "unit_of_measurement": unit, "state_class": "measurement",
            });
            look(state, shown)
        })
    };
    let pressed = |name: String, class: &str, types: &[&str]| {
        let look = (None, json!({ "device_class": class, "event_types": types }));
        vec![thing("event", id.clone(), name, look)]
    };
    let wall_switch =
        |types: &[&str]| pressed(Part::WallSwitch.name(&name, language), "button", types);
    match channel.function() {
        Function::SwitchActuator => {
            let state = flag(channel, Pairing::InfoOnOff).map(on_off);
            main("switch", look(state, json!({ "device_class": "switch" })))
        }
        Function::DimmingActuator => main("light", light(channel, false)),
        Function::ColorTemperatureActuator => main("light", light(channel, true)),
        Function::ShutterActuator
        | Function::BlindActuator
        | Function::AtticBlindActuator
        | Function::AwningActuator => main("cover", cover(channel)),
        Function::RoomTemperatureController | Function::RadiatorThermostat => {
            main("climate", thermostat(channel))
        }
        Function::DoorOpener => {
            let state = flag(channel, Pairing::InfoOnOff);
            let state = state.map(|is_open| if is_open { "unlocked" } else { "locked" });
            main("lock", look(state.map(str::to_owned), json!({})))
        }
        Function::Trigger => main("button", (None, json!({}))),
        Function::MovementDetector => [
            alarm(Pairing::TimedMovement, Part::Motion, "motion"),
            measured(
                Pairing::BrightnessLevel,
                Part::Illuminance,
                "illuminance",
                "lx",
            ),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Function::WindowDoorSensor => [
            alarm(Pairing::WindowDoor, Part::Window, "window"),
            part(
                "sensor",
                Pairing::WindowDoorPosition,
                Part::WindowPosition,
                &|pairing| {
                    let state = match said(channel, pairing) {
                        Some("0") => Some("closed"),
                        Some("33") => Some("tilted"),
                        Some("100") => Some("open"),
                        _ => None,
                    };
                    let options = json!({
                        "device_class": "enum", "options": ["closed", "tilted", "open"],
                    });
                    look(state.map(str::to_owned), options)
                },
            ),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Function::BrightnessSensor => [
            measured(
                Pairing::BrightnessLevel,
                Part::Illuminance,
                "illuminance",
                "lx",
            ),
            alarm(Pairing::BrightnessAlarm, Part::BrightLight, "light"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Function::RainSensor => alarm(Pairing::RainAlarm, Part::Rain, "moisture")
            .into_iter()
            .collect(),
        Function::TemperatureSensor => [
            measured(
                Pairing::OutdoorTemperature,
                Part::Temperature,
                "temperature",
                "°C",
            ),
            alarm(Pairing::FrostAlarm, Part::Frost, "cold"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Function::WindSensor => [
            measured(Pairing::WindSpeed, Part::WindSpeed, "wind_speed", "m/s"),
            measured(
                Pairing::WindForce,
                Part::WindForce,
                "wind_speed",
                "Beaufort",
            ),
            alarm(Pairing::WindAlarm, Part::StrongWind, "moving"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Function::SmokeDetector => alarm(Pairing::FireAlarm, Part::Smoke, "smoke")
            .into_iter()
            .collect(),
        Function::CarbonMonoxideSensor => alarm(
            Pairing::CarbonMonoxideAlarm,
            Part::CarbonMonoxide,
            "carbon_monoxide",
        )
        .into_iter()
        .collect(),
        Function::SwitchSensor | Function::StaircaseLightSensor => wall_switch(&["on", "off"]),
        Function::DimmingSensor => wall_switch(&[
            "on",
            "off",
            "longpress_up",
            "longpress_up_release",
            "longpress_down",
            "longpress_down_release",
        ]),
        Function::BlindSensor => wall_switch(&["move_up", "move_down", "step_up", "step_down"]),
        Function::DoorRinging => pressed(name.clone(), "doorbell", &["ring"]),
        // A scene cannot be started from here, and says nothing.
        Function::Scene => Vec::new(),
    }
}

/// The type of the event when a wall switch or a door bell says `value` for
/// `pairing`, `None` if that is no press.
pub fn press(function: Function, pairing: Pairing, value: &str) -> Option<&'static str> {
    let event = match (function, pairing, value) {
        (
            Function::SwitchSensor | Function::DimmingSensor | Function::StaircaseLightSensor,
            Pairing::SwitchOnOff,
            value,
        )
        | (Function::StaircaseLightSensor, Pairing::TimedStartStop, value) => match value {
            "0" => "off",
            "1" => "on",
            _ => return None,
        },
        (Function::DimmingSensor, Pairing::RelativeDimming, value) => match value {
            "9" => "longpress_up",
            "8" => "longpress_up_release",
            "1" => "longpress_down",
            "0" => "longpress_down_release",
            _ => return None,
        },
        (Function::BlindSensor, Pairing::MoveUpDown, "0") => "move_up",
        (Function::BlindSensor, Pairing::MoveUpDown, "1") => "move_down",
        (Function::BlindSensor, Pairing::StopStep, "0") => "step_up",
        (Function::BlindSensor, Pairing::StopStep, "1") => "step_down",
        // The end of the ringing is no ringing.
        (Function::DoorRinging, Pairing::TimedStartStop, value) if value != "0" => "ring",
        _ => return None,
    };
    Some(event)
}

/// A brightness from 1 to 255 for one in percent (`value_to_brightness`,
/// `util/color.py`).
fn of_255(percent: f64) -> i64 {
    whole((percent * 255.0 / 100.0).round_ties_even()).clamp(1, 255)
}

fn light(channel: &Channel, has_white: bool) -> Look {
    let is_on = flag(channel, Pairing::InfoOnOff);
    // What a lamp that is off would show is not what it shows.
    let when_on = |value: Option<i64>| json!(value.filter(|_| is_on == Some(true)));
    let mode = if has_white {
        "color_temp"
    } else {
        "brightness"
    };
    let brightness = percent(channel, Pairing::InfoBrightness).map(of_255);
    let mut shown = json!({
        "supported_color_modes": [mode],
        "color_mode": (is_on == Some(true)).then_some(mode),
        "brightness": when_on(brightness),
    });
    if has_white {
        // The settings of the channel say how warm and how cold it can be.
        let kelvin = |number| channel.parameter(number)?.trim().parse::<f64>().ok();
        let limits = kelvin(0xf6).zip(kelvin(0xf5));
        let limits = limits.filter(|(warmest, coldest)| 0.0 < *warmest && warmest < coldest);
        let white = percent(channel, Pairing::InfoColorTemperature)
            .zip(limits)
            .map(|(part, (warmest, coldest))| {
                whole((coldest - warmest).mul_add(part / 100.0, warmest).round())
            });
        shown["color_temp_kelvin"] = when_on(white);
        if let Some((warmest, coldest)) = limits {
            shown["min_color_temp_kelvin"] = json!(whole(warmest));
            shown["max_color_temp_kelvin"] = json!(whole(coldest));
        }
    }
    look(is_on.map(on_off), shown)
}

/// Free@home counts from open to closed, Home Assistant from closed to open.
/// An awning is counted from in to out by both.
fn cover(channel: &Channel) -> Look {
    let is_awning = channel.function() == Function::AwningActuator;
    let position = percent(channel, Pairing::InfoBlindPosition)
        .map(|part| whole(if is_awning { part } else { 100.0 - part }));
    let slats = percent(channel, Pairing::InfoSlatPosition).map(|part| whole(100.0 - part));
    let is_closed = position.map(|position| position == 0);
    let state = match (said(channel, Pairing::InfoMove), is_awning) {
        (Some("2"), false) | (Some("3"), true) => Some("opening"),
        (Some("3"), false) | (Some("2"), true) => Some("closing"),
        _ => is_closed.map(|is_closed| if is_closed { "closed" } else { "open" }),
    };
    let class = match channel.function() {
        Function::ShutterActuator => "blind",
        Function::AtticBlindActuator => "window",
        Function::AwningActuator => "awning",
        _ => "shutter",
    };
    let mut features = OPEN_CLOSE_STOP;
    if channel.input(Pairing::SetBlindPosition).is_some() {
        features |= SET_POSITION;
    }
    if channel.input(Pairing::SetSlatPosition).is_some() {
        features |= SET_TILT_POSITION;
    }
    let mut shown = json!({
        "device_class": class, "supported_features": features, "is_closed": is_closed,
    });
    if position.is_some() {
        shown["current_position"] = json!(position);
    }
    if slats.is_some() {
        shown["current_tilt_position"] = json!(slats);
    }
    look(state.map(str::to_owned), shown)
}

/// What a thermostat says about how it works, one bit for each thing.
const SAVES_ENERGY: u32 = 0x04;
const HEATS: u32 = 0x20;
const RESTS: u32 = 0x40;

/// The mode of a thermostat that is on.
pub const fn mode_when_on(function: Function) -> &'static str {
    match function {
        Function::RadiatorThermostat => "heat",
        _ => "heat_cool",
    }
}

fn thermostat(channel: &Channel) -> Look {
    let is_on = flag(channel, Pairing::ControllerOnOff);
    let mode = mode_when_on(channel.function());
    let indication = number(channel, Pairing::StateIndication);
    let indication = indication.and_then(|bits| u32::try_from(whole(bits)).ok());
    let has = |bit: u32| indication.map(|bits| bits & bit != 0);
    let mut shown = json!({
        "hvac_modes": [mode, "off"],
        "min_temp": LOWEST,
        "max_temp": HIGHEST,
        "target_temp_step": STEP,
        "preset_modes": ["none", "eco"],
        "supported_features": THERMOSTAT,
        "current_temperature": number(channel, Pairing::InfoCurrentTemperature),
        "temperature": number(channel, Pairing::TargetTemperature).filter(|_| is_on == Some(true)),
        "preset_mode": has(SAVES_ENERGY).map(|saves| if saves { "eco" } else { "none" }),
    });
    let action = if channel.function() == Function::RadiatorThermostat {
        let demand = percent(channel, Pairing::HeatingDemand);
        let heats = flag(channel, Pairing::HeatingActive).unwrap_or_default();
        shown["heating"] = json!(demand);
        let is_heating = heats || demand.is_some_and(|demand| demand > 0.0);
        Some(if is_heating { "heating" } else { "idle" })
    } else {
        let heating = percent(channel, Pairing::HeatingValue);
        let cooling = percent(channel, Pairing::CoolingValue);
        shown["heating"] = json!(heating);
        shown["cooling"] = json!(cooling);
        let flows = |value: Option<f64>| value.is_some_and(|value| value > 0.0);
        match (has(RESTS), has(HEATS)) {
            (Some(true), _) => Some("idle"),
            (_, Some(true)) => Some(if flows(heating) { "heating" } else { "idle" }),
            (_, Some(false)) => Some(if flows(cooling) { "cooling" } else { "idle" }),
            // It does not say how it works, only how much.
            _ if heating.is_none() && cooling.is_none() => None,
            _ => {
                let (heating, cooling) = (heating.unwrap_or(0.0), cooling.unwrap_or(0.0));
                Some(if heating > cooling {
                    "heating"
                } else if cooling > heating {
                    "cooling"
                } else {
                    "idle"
                })
            }
        }
    };
    let action = is_on.and_then(|is_on| if is_on { action } else { Some("off") });
    shown["hvac_action"] = json!(action);
    let state = is_on.map(|is_on| if is_on { mode } else { "off" }.to_owned());
    look(state, shown)
}

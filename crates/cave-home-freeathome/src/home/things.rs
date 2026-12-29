// SPDX-License-Identifier: Apache-2.0
//! What the access point knows, as things of the home: which lamps, blinds,
//! thermostats and sensors there are, how they are called, where they are and
//! how they are.
//!
//! Home Assistant has no free@home of its own. Which entities a device has,
//! their domains, classes and units are those of `local-abbfreeathome-hass`
//! (MIT, <https://github.com/kingsleyadam/local-abbfreeathome-hass>), read on
//! 2026-12-23; how such an entity looks, those of Home Assistant
//! (`components/{cover,climate,light,lock,event,valve}/entity.py`), in the
//! release that `parity.manifest.toml` names.

use super::way::Target;
use super::words::Part;
use cave_home_free_home::{Channel, Device, Function, Lang, Pairing, SysAp};
use cave_home_hub::color;
use cave_home_hub::feature::cover as feature;
use cave_home_hub::feature::valve;
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The device family of this adapter, and the scope of its identifiers.
pub const PLATFORM: &str = "freeathome";
const MANUFACTURER: &str = "ABB Busch-Jaeger";

/// The temperatures a thermostat takes, in degrees Celsius.
const LOWEST: f64 = 7.0;
const HIGHEST: f64 = 35.0;
/// The steps it takes them in.
const STEP: f64 = 0.5;

/// A thermostat has a temperature, a way to save energy, and can be switched
/// (`ClimateEntityFeature`).
const THERMOSTAT: u32 = 1 | 16 | 128 | 256;

/// It is opened and closed by its position (`ValveEntityFeature`).
const VALVE: u32 = valve::OPEN | valve::CLOSE | valve::SET_POSITION;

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
    /// How many channels nobody has put into a room or on a floor that would be
    /// something in the home.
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
                let things = things(device, channel, language);
                if channel.floor().is_some() || channel.room().is_some() {
                    view.things.extend(things);
                } else if !things.is_empty() {
                    view.unplaced += 1;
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

/// `value` with so many `digits` behind the point.
fn rounded(value: f64, digits: usize) -> f64 {
    format!("{value:.digits$}").parse().unwrap_or(value)
}

/// A temperature. A thermostat shows tenths of a degree (`display_temp`,
/// `helpers/temperature.py`).
fn degrees(channel: &Channel, pairing: Pairing) -> Option<f64> {
    number(channel, pairing).map(|degrees| rounded(degrees, 1))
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
    let maker = Maker {
        device,
        channel,
        language,
        id: format!("{}_{}", device.serial, channel.id()),
        name,
    };
    let sensors = match channel.function() {
        Function::SwitchActuator => {
            let state = flag(channel, Pairing::InfoOnOff).map(on_off);
            let shown = json!({ "device_class": "switch" });
            return maker.main("switch", look(state, shown));
        }
        Function::DimmingActuator | Function::ColorTemperatureActuator => {
            return maker.main("light", light(channel));
        }
        Function::ShutterActuator
        | Function::BlindActuator
        | Function::AtticBlindActuator
        | Function::AwningActuator => return maker.main("cover", cover(channel)),
        Function::RoomTemperatureController | Function::RadiatorThermostat => {
            return maker.main("climate", thermostat(channel));
        }
        Function::DoorOpener => {
            let state = flag(channel, Pairing::InfoOnOff);
            let state = state.map(|is_open| if is_open { "unlocked" } else { "locked" });
            // It has no latch to pull.
            let shown = json!({ "supported_features": 0 });
            return maker.main("lock", look(state.map(str::to_owned), shown));
        }
        Function::Trigger => return maker.main("button", (None, json!({}))),
        Function::SwitchSensor | Function::StaircaseLightSensor => {
            return maker.wall_switch(&["on", "off"]);
        }
        Function::DimmingSensor => {
            return maker.wall_switch(&[
                "on",
                "off",
                "longpress_up",
                "longpress_up_release",
                "longpress_down",
                "longpress_down_release",
            ]);
        }
        Function::BlindSensor => {
            return maker.wall_switch(&["move_up", "move_down", "step_up", "step_down"]);
        }
        Function::DoorRinging => return maker.pressed(maker.name.clone(), "doorbell", &["ring"]),
        Function::HeatingActuator
        | Function::CoolingActuator
        | Function::HeatingCoolingActuator => return maker.valves(),
        // A scene cannot be started from here, and says nothing.
        Function::Scene => return Vec::new(),
        Function::MovementDetector => vec![
            maker.alarm(Pairing::TimedMovement, Part::Motion, "motion"),
            maker.measured(Pairing::BrightnessLevel, Part::Illuminance, ILLUMINANCE),
        ],
        Function::WindowDoorSensor => vec![
            maker.alarm(Pairing::WindowDoor, Part::Window, "window"),
            maker.window_position(),
        ],
        Function::BrightnessSensor => vec![
            maker.measured(Pairing::BrightnessLevel, Part::Illuminance, ILLUMINANCE),
            maker.alarm(Pairing::BrightnessAlarm, Part::BrightLight, "light"),
        ],
        Function::RainSensor => vec![maker.alarm(Pairing::RainAlarm, Part::Rain, "moisture")],
        Function::TemperatureSensor => vec![
            maker.measured(Pairing::OutdoorTemperature, Part::Temperature, TEMPERATURE),
            maker.alarm(Pairing::FrostAlarm, Part::Frost, "cold"),
        ],
        Function::WindSensor => vec![
            maker.measured(Pairing::WindSpeed, Part::WindSpeed, WIND_SPEED),
            maker.measured(Pairing::WindForce, Part::WindForce, WIND_FORCE),
            maker.alarm(Pairing::WindAlarm, Part::StrongWind, "moving"),
        ],
        Function::AirQualitySensor => vec![
            maker.measured(Pairing::CarbonDioxide, Part::CarbonDioxide, CARBON_DIOXIDE),
            maker.alarm(Pairing::CarbonDioxideAlarm, Part::MuchCarbonDioxide, "gas"),
            maker.voc_index(),
            maker.alarm(Pairing::VocAlarm, Part::ManyVoc, "gas"),
            maker.measured(Pairing::Humidity, Part::Humidity, HUMIDITY),
        ],
        Function::SmokeDetector => vec![maker.alarm(Pairing::FireAlarm, Part::Smoke, "smoke")],
        Function::CarbonMonoxideSensor => vec![maker.alarm(
            Pairing::CarbonMonoxideAlarm,
            Part::CarbonMonoxide,
            "carbon_monoxide",
        )],
    };
    sensors.into_iter().flatten().collect()
}

/// The class and the unit of what a sensor measures.
type Measure = (&'static str, &'static str);

const CARBON_DIOXIDE: Measure = ("carbon_dioxide", "ppm");
const HUMIDITY: Measure = ("humidity", "%");

const ILLUMINANCE: Measure = ("illuminance", "lx");
const TEMPERATURE: Measure = ("temperature", "°C");
const WIND_SPEED: Measure = ("wind_speed", "m/s");
const WIND_FORCE: Measure = ("wind_speed", "Beaufort");

/// Makes the things of one channel.
struct Maker<'a> {
    device: &'a Device,
    channel: &'a Channel,
    language: Lang,
    id: String,
    name: String,
}

impl Maker<'_> {
    fn thing(
        &self,
        domain: &'static str,
        unique_id: String,
        name: String,
        (state, shown): Look,
    ) -> Thing {
        let device = self.device;
        let called = device.display_name.as_ref().unwrap_or(&self.name);
        Thing {
            domain,
            unique_id,
            name,
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), device.serial.to_string())],
                manufacturer: Some(MANUFACTURER.to_owned()),
                name: Some(called.clone()),
                serial_number: Some(device.serial.to_string()),
                hw_version: device.model.clone(),
                ..DeviceInfo::default()
            },
            device_spot: spot_of(device),
            spot: spot(self.channel.floor(), self.channel.room()),
            target: None,
            is_available: !device.is_unresponsive,
            state,
            attributes: attributes(&shown),
        }
    }

    /// The one thing a channel is that takes commands.
    fn main(&self, domain: &'static str, look: Look) -> Vec<Thing> {
        let target = Target::new(&self.device.serial, self.channel);
        vec![Thing {
            target: Some(target),
            ..self.thing(domain, self.id.clone(), self.name.clone(), look)
        }]
    }

    /// One of several things a sensor says, if it can say it.
    fn part(
        &self,
        domain: &'static str,
        pairing: Pairing,
        part: Part,
        look: Look,
    ) -> Option<Thing> {
        self.channel.output(pairing)?;
        let unique_id = format!("{}_{:04x}", self.id, pairing.id());
        let name = part.name(&self.name, self.language);
        Some(self.thing(domain, unique_id, name, look))
    }

    fn alarm(&self, pairing: Pairing, part: Part, class: &str) -> Option<Thing> {
        let state = flag(self.channel, pairing).map(on_off);
        let mut shown = json!({ "device_class": class });
        if matches!(part, Part::Rain | Part::MuchCarbonDioxide | Part::ManyVoc) {
            // Not in Home Assistant. By its class it would be a leak, or gas that burns.
            shown["danger"] = json!(false);
        }
        self.part("binary_sensor", pairing, part, look(state, shown))
    }

    fn measured(&self, pairing: Pairing, part: Part, (class, unit): Measure) -> Option<Thing> {
        let state = number(self.channel, pairing).map(|number| number.to_string());
        let shown = json!({
            "device_class": class, "unit_of_measurement": unit, "state_class": "measurement",
        });
        self.part("sensor", pairing, part, look(state, shown))
    }

    /// A number without a unit, for which Home Assistant has no class.
    fn voc_index(&self) -> Option<Thing> {
        let pairing = Pairing::VocIndex;
        let state = number(self.channel, pairing).map(|number| number.to_string());
        let look = look(state, json!({ "state_class": "measurement" }));
        self.part("sensor", pairing, Part::Voc, look)
    }

    /// One valve, or one for heating and one for cooling.
    fn valves(&self) -> Vec<Thing> {
        let heating = (Pairing::HeatingValue, Pairing::InfoHeatingValue);
        let cooling = (Pairing::CoolingValue, Pairing::InfoCoolingValue);
        let points = match self.channel.function() {
            Function::HeatingActuator => heating,
            Function::CoolingActuator => cooling,
            _ => {
                let valves = [(Part::Heating, heating), (Part::Cooling, cooling)];
                let valves = valves.map(|(part, points)| {
                    let unique_id = format!("{}_{:04x}", self.id, points.1.id());
                    self.valve(unique_id, part.name(&self.name, self.language), points)
                });
                return valves.into();
            }
        };
        vec![self.valve(self.id.clone(), self.name.clone(), points)]
    }

    /// A valve that is set at the first datapoint and says at the second one how
    /// far it is open.
    fn valve(&self, unique_id: String, name: String, (set, info): (Pairing, Pairing)) -> Thing {
        let position = percent(self.channel, info).map(whole);
        let state = position.map(|position| if position == 0 { "closed" } else { "open" });
        let shown = json!({
            "device_class": "water", "current_position": position,
            "is_closed": position.map(|position| position == 0),
            "supported_features": VALVE,
        });
        let look = look(state.map(str::to_owned), shown);
        Thing {
            target: Some(Target::new(&self.device.serial, self.channel).valve(set)),
            ..self.thing("valve", unique_id, name, look)
        }
    }

    fn window_position(&self) -> Option<Thing> {
        let pairing = Pairing::WindowDoorPosition;
        let state = match said(self.channel, pairing) {
            Some("0") => Some("closed"),
            Some("33") => Some("tilted"),
            Some("100") => Some("open"),
            _ => None,
        };
        let options = ["closed", "tilted", "open"];
        let shown = json!({ "device_class": "enum", "options": options });
        let look = look(state.map(str::to_owned), shown);
        self.part("sensor", pairing, Part::WindowPosition, look)
    }

    fn pressed(&self, name: String, class: &str, types: &[&str]) -> Vec<Thing> {
        let look = (None, json!({ "device_class": class, "event_types": types }));
        vec![self.thing("event", self.id.clone(), name, look)]
    }

    fn wall_switch(&self, types: &[&str]) -> Vec<Thing> {
        let name = Part::WallSwitch.name(&self.name, self.language);
        self.pressed(name, "button", types)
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

/// The warmest and the coldest white of a lamp in kelvin, if it can be told
/// how white to be: the settings of the channel say so.
pub fn whites(channel: &Channel) -> Option<(f64, f64)> {
    if channel.function() != Function::ColorTemperatureActuator {
        return None;
    }
    channel.input(Pairing::SetColorTemperature)?;
    let kelvin = |number| channel.parameter(number)?.trim().parse::<f64>().ok();
    let whites = kelvin(0xf6).zip(kelvin(0xf5));
    whites.filter(|(warmest, coldest)| 0.0 < *warmest && warmest < coldest)
}

/// A hue and a saturation, and the same as red, green and blue and as a place in
/// the colour space.
fn of_white((hue, saturation): (f64, f64)) -> [Value; 3] {
    [
        json!([rounded(hue, 3), rounded(saturation, 3)]),
        json!(color::hs_to_rgb(hue, saturation)),
        json!(color::hs_to_xy(hue, saturation)),
    ]
}

fn light(channel: &Channel) -> Look {
    let is_on = flag(channel, Pairing::InfoOnOff);
    let whites = whites(channel);
    let mode = if whites.is_some() {
        "color_temp"
    } else if channel.input(Pairing::SetBrightness).is_some() {
        "brightness"
    } else {
        "onoff"
    };
    // What a lamp that is off would show is not what it shows.
    let when_on = |value: Option<i64>| json!(value.filter(|_| is_on == Some(true)));
    let mut shown = json!({
        "supported_color_modes": [mode],
        "color_mode": (is_on == Some(true)).then_some(mode),
        "supported_features": 0,
    });
    if mode != "onoff" {
        let brightness = percent(channel, Pairing::InfoBrightness).map(of_255);
        shown["brightness"] = when_on(brightness);
    }
    if let Some((warmest, coldest)) = whites {
        let white = percent(channel, Pairing::InfoColorTemperature)
            .map(|part| whole((coldest - warmest).mul_add(part / 100.0, warmest).round()));
        shown["color_temp_kelvin"] = when_on(white);
        // The white as a colour, as Home Assistant has it.
        let kelvin = white.filter(|_| is_on == Some(true));
        let hs = kelvin
            .and_then(|kelvin| u32::try_from(kelvin).ok())
            .map(color::kelvin_to_hs);
        let [hs_color, rgb_color, xy_color] = hs.map_or_else(Default::default, of_white);
        shown["hs_color"] = hs_color;
        shown["rgb_color"] = rgb_color;
        shown["xy_color"] = xy_color;
        shown["min_color_temp_kelvin"] = json!(whole(warmest));
        shown["max_color_temp_kelvin"] = json!(whole(coldest));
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
    let mut features = feature::OPEN | feature::CLOSE | feature::STOP;
    if channel.input(Pairing::SetBlindPosition).is_some() {
        features |= feature::SET_POSITION;
    }
    if channel.input(Pairing::SetSlatPosition).is_some() {
        features |= feature::OPEN_TILT | feature::CLOSE_TILT | feature::SET_TILT_POSITION;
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
    if features & feature::SET_TILT_POSITION != 0 {
        // What `open_cover_tilt` and `close_cover_tilt` do with them.
        shown["open_tilt_position"] = json!(100);
        shown["closed_tilt_positions"] = json!([0]);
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
        "temperature_unit": "°C",
        "preset_modes": ["none", "eco"],
        "supported_features": THERMOSTAT,
        "current_temperature": degrees(channel, Pairing::InfoCurrentTemperature),
        "temperature": degrees(channel, Pairing::TargetTemperature).filter(|_| is_on == Some(true)),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever gives a spare output a room finds it in the home. A scene is not
    /// there with a room either.
    #[test]
    fn only_what_a_room_brings_into_the_home_is_missing_one() -> serde_json::Result<()> {
        for (function, expected) in [("7", 1), ("4800", 0), ("7777", 0)] {
            let channel = json!({ "functionID": function, "inputs": {}, "outputs": {} });
            let device = json!({ "displayName": "One", "channels": { "ch0000": channel } });
            let known = json!({ "00000000-0000-0000-0000-000000000000": {
                "sysapName": "Example house", "devices": { "ABB7F5000001": device },
            } });
            let house = SysAp::parse_get_all(&known.to_string());
            let house = house.map_err(serde::de::Error::custom)?;
            let view = View::of(&house, Lang::En);
            assert_eq!(view.unplaced, expected, "{function}");
            assert!(view.things.is_empty(), "{function}");
        }
        Ok(())
    }
}

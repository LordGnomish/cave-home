// SPDX-License-Identifier: Apache-2.0
//! A device in the words of the home: its entities, their names, their states
//! and their attributes.
//!
//! The names of attributes and device classes are those of Home Assistant,
//! release 2026.12.3 (`components/light`, `components/sensor/const.py`,
//! `components/binary_sensor`).

use cave_home_hub::feature::light::{EFFECT, FLASH, TRANSITION};
use cave_home_hub::{Attributes, DeviceInfo, NewEntity, color};
use serde_json::json;

use super::{PLATFORM, climate, covers, locks};
use crate::color_control::{COLOR_CONTROL_CLUSTER_ID as COLOUR, attribute_id as colour_attribute};
use crate::ias_zone::{
    IAS_ZONE_CLUSTER_ID as IAS_ZONE, ZoneStatus, ZoneType, attribute_id as zone_attribute,
};
use crate::level_control::LevelCommand;
use crate::level_control::{LEVEL_CONTROL_CLUSTER_ID as LEVEL, MoveMode, StepMode};
use crate::mesh::{
    CLIMATE, COOL_TO, COVER, HEAT_TO, LIFT, LOCAL_TEMPERATURE, LOCK, LOCK_STATE, RUNNING_STATE,
    SYSTEM_MODE, TILT,
};
use crate::mesh::{Colour, Covering, Device, DoorLock, Endpoint, Thermostat};
use crate::occupancy_sensing::{OCCUPANCY_SENSING_CLUSTER_ID as OCCUPANCY, Occupancy};
use crate::onoff::{ON_OFF_CLUSTER_ID as ON_OFF, OnOffCommand};
use crate::zcl::data_type::AttributeValue;

const POWER: u16 = 0x0001;
pub const IDENTIFY: u16 = 0x0003;
const SCENES: u16 = 0x0005;
const ILLUMINANCE: u16 = 0x0400;
const TEMPERATURE: u16 = 0x0402;
const HUMIDITY: u16 = 0x0405;
/// `BatteryPercentageRemaining`
const BATTERY: u16 = 0x0021;
/// The attribute with the state of every other cluster here.
const FIRST: u16 = 0x0000;

/// The effects of a lamp that can run through its colours, by the names Home
/// Assistant has for them (`EFFECT_OFF`, `EFFECT_COLORLOOP`).
pub const EFFECT_OFF: &str = "off";
pub const EFFECT_LOOP: &str = "colorloop";

/// How many characters of a name are kept, as for the other device families.
const LONGEST: usize = 64;

/// What a button can say.
pub const EVENT_TYPES: [&str; 9] = [
    "on",
    "off",
    "toggle",
    "step_up",
    "step_down",
    "move_up",
    "move_down",
    "stop",
    "scene",
];

/// One entity of a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thing {
    pub endpoint: u8,
    pub what: What,
    /// What is behind the name of the device to tell it from the others.
    suffix: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Light(LightKind),
    Switch,
    Cover(Covering),
    Climate(Thermostat),
    Lock(DoorLock),
    Zone(ZoneType),
    Occupancy,
    Temperature,
    Humidity,
    Illuminance,
    Battery,
    Button,
}

/// What a lamp can do besides being on and off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LightKind {
    pub dims: bool,
    /// Whether it can make itself noticed.
    pub flashes: bool,
    pub colour: Option<Colour>,
}

pub fn is_battery((_, cluster, attribute): (u8, u16, u16)) -> bool {
    (cluster, attribute) == (POWER, BATTERY)
}

/// Whether a value counts also before there is an entity for it: whether there is
/// a battery to show is only known by it, and an alarm is told once.
pub fn comes_early(place: (u8, u16, u16)) -> bool {
    let (_, cluster, attribute) = place;
    is_battery(place) || (cluster, attribute) == (IAS_ZONE, zone_attribute::ZONE_STATUS)
}

/// Whether what an endpoint switches is a lamp, by its device id: those of
/// Home Automation and Zigbee Lighting & Occupancy, and those Light Link had
/// (Zigbee Lighting & Occupancy Device Specification 1.0, Table 1).
fn is_lamp(endpoint: &Endpoint) -> bool {
    const LIGHT_LINK: u16 = 0xc05e;
    let kind = endpoint.device_type;
    endpoint.serves(COLOUR)
        || if endpoint.profile == LIGHT_LINK {
            matches!(kind, 0x0000 | 0x0100 | 0x0200 | 0x0210 | 0x0220)
        } else {
            matches!(kind, 0x0100..=0x0102 | 0x010c | 0x010d)
        }
}

/// The entities of a device.
pub fn things(device: &Device, has_battery: bool) -> Vec<Thing> {
    let mut found: Vec<(u8, What)> = Vec::new();
    for endpoint in &device.endpoints {
        let mut add = |what| found.push((endpoint.id, what));
        if endpoint.serves(ON_OFF) {
            add(if is_lamp(endpoint) {
                What::Light(LightKind {
                    dims: endpoint.serves(LEVEL),
                    flashes: endpoint.serves(IDENTIFY),
                    colour: endpoint.colour,
                })
            } else {
                What::Switch
            });
        }
        if let Some(cover) = endpoint.cover {
            add(What::Cover(cover));
        }
        if let Some(climate) = endpoint.climate {
            add(What::Climate(climate));
        }
        if let Some(lock) = endpoint.lock.filter(|lock| lock.has_state) {
            add(What::Lock(lock));
        }
        if let Some(zone) = endpoint.zone {
            add(What::Zone(ZoneType::from_u16(zone.kind)));
        }
        for (cluster, what) in [
            (OCCUPANCY, What::Occupancy),
            (TEMPERATURE, What::Temperature),
            (HUMIDITY, What::Humidity),
            (ILLUMINANCE, What::Illuminance),
        ] {
            if endpoint.serves(cluster) {
                add(what);
            }
        }
        if [ON_OFF, LEVEL, SCENES].iter().any(|id| endpoint.uses(*id)) {
            add(What::Button);
        }
    }
    if has_battery {
        let with_power = device.serving(POWER).map(|endpoint| endpoint.id);
        found.extend(with_power.map(|id| (id, What::Battery)));
    }
    let is_main = |(_, what): &&(u8, What)| what.measures().is_none();
    let is_alone = found.iter().filter(is_main).count() == 1;
    found
        .iter()
        .map(|(endpoint, what)| {
            let same = found
                .iter()
                .filter(|(_, other)| other.is_like(what))
                .count();
            let number = (same > 1).then(|| endpoint.to_string());
            // What a device is above all has its name.
            let word = if what.measures().is_none() && is_alone {
                None
            } else {
                what.measures()
                    .map(|(_, name, _)| name.to_owned())
                    .or_else(|| {
                        let is_only_one_of_its_kind = same == 1;
                        is_only_one_of_its_kind.then(|| what.word().to_owned())
                    })
            };
            let words: Vec<String> = word.into_iter().chain(number).collect();
            Thing {
                endpoint: *endpoint,
                what: what.clone(),
                suffix: (!words.is_empty()).then(|| words.join(" ")),
            }
        })
        .collect()
}

impl What {
    const fn domain(&self) -> &'static str {
        match self {
            Self::Light(_) => "light",
            Self::Switch => "switch",
            Self::Cover(_) => "cover",
            Self::Climate(_) => "climate",
            Self::Lock(_) => "lock",
            Self::Zone(_) | Self::Occupancy => "binary_sensor",
            Self::Temperature | Self::Humidity | Self::Illuminance | Self::Battery => "sensor",
            Self::Button => "event",
        }
    }

    /// The cluster an entity belongs to, which makes its unique id.
    const fn cluster(&self) -> u16 {
        match self {
            Self::Light(_) | Self::Switch | Self::Button => ON_OFF,
            Self::Cover(_) => COVER,
            Self::Climate(_) => CLIMATE,
            Self::Lock(_) => LOCK,
            Self::Zone(_) => IAS_ZONE,
            Self::Occupancy => OCCUPANCY,
            Self::Temperature => TEMPERATURE,
            Self::Humidity => HUMIDITY,
            Self::Illuminance => ILLUMINANCE,
            Self::Battery => POWER,
        }
    }

    fn is_like(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// For something with a number: its unit, its name and its device class.
    const fn measures(&self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Self::Temperature => Some(("°C", "temperature", "temperature")),
            Self::Humidity => Some(("%", "humidity", "humidity")),
            Self::Illuminance => Some(("lx", "illuminance", "illuminance")),
            Self::Battery => Some(("%", "battery", "battery")),
            _ => None,
        }
    }

    fn word(&self) -> &'static str {
        match self {
            Self::Light(_) => "light",
            Self::Switch => "switch",
            Self::Button => "button",
            Self::Climate(_) => "heating",
            Self::Lock(_) => "lock",
            other => other.device_class().unwrap_or("sensor"),
        }
    }

    const fn device_class(&self) -> Option<&'static str> {
        match self {
            Self::Zone(ZoneType::MotionSensor) => Some("motion"),
            Self::Zone(ZoneType::ContactSwitch | ZoneType::Other(0x0016)) => Some("opening"),
            Self::Zone(ZoneType::FireSensor) => Some("smoke"),
            Self::Zone(ZoneType::WaterSensor) => Some("moisture"),
            Self::Zone(ZoneType::CarbonMonoxide) => Some("carbon_monoxide"),
            Self::Zone(ZoneType::VibrationMovement) => Some("vibration"),
            Self::Zone(ZoneType::GlassBreak) => Some("glass_break"),
            Self::Occupancy => Some("occupancy"),
            Self::Cover(cover) => covers::class(*cover),
            _ => None,
        }
    }

    /// Whether the value of this attribute is in the state of the entity.
    pub const fn shows(&self, cluster: u16, attribute: u16) -> bool {
        match self {
            Self::Light(_) => match cluster {
                ON_OFF | LEVEL => attribute == FIRST,
                COLOUR => matches!(
                    attribute,
                    colour_attribute::CURRENT_HUE
                        | colour_attribute::CURRENT_SATURATION
                        | colour_attribute::CURRENT_X
                        | colour_attribute::CURRENT_Y
                        | colour_attribute::COLOR_TEMPERATURE_MIREDS
                        | colour_attribute::COLOR_MODE
                        | colour_attribute::COLOR_LOOP_ACTIVE
                ),
                _ => false,
            },
            Self::Button => false,
            Self::Cover(_) => cluster == COVER && matches!(attribute, LIFT | TILT),
            Self::Climate(_) => {
                cluster == CLIMATE
                    && matches!(
                        attribute,
                        LOCAL_TEMPERATURE | COOL_TO | HEAT_TO | SYSTEM_MODE | RUNNING_STATE
                    )
            }
            Self::Lock(_) => cluster == LOCK && attribute == LOCK_STATE,
            Self::Battery => cluster == POWER && attribute == BATTERY,
            Self::Zone(_) => cluster == IAS_ZONE && attribute == zone_attribute::ZONE_STATUS,
            other => cluster == other.cluster() && attribute == FIRST,
        }
    }
}

/// `text` as one short line, `None` if nothing is left.
fn one_line(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// An entity as the home is to know it.
pub fn entity(device: &Device, thing: &Thing) -> NewEntity {
    let address = device.address.to_string();
    let manufacturer = device.manufacturer.as_deref().and_then(one_line);
    let model = device.model.as_deref().and_then(one_line);
    // What it calls itself. One that has no name is at least told from others.
    let name = model
        .clone()
        .or_else(|| manufacturer.clone())
        .unwrap_or_else(|| format!("Zigbee {}", &address[12..]));
    let with_colons: Vec<&str> = (0..8)
        .map(|byte| &address[byte * 2..byte * 2 + 2])
        .collect();
    NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id: format!("{address}-{}-{}", thing.endpoint, thing.what.cluster()),
        domain: thing.what.domain().to_owned(),
        name: thing
            .suffix
            .as_ref()
            .map_or_else(|| name.clone(), |suffix| format!("{name} {suffix}")),
        device: Some(DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), address.clone())],
            // As Home Assistant writes it (`CONNECTION_ZIGBEE`).
            connections: vec![("zigbee".to_owned(), with_colons.join(":"))],
            manufacturer,
            model,
            name: Some(name),
            ..DeviceInfo::default()
        }),
    }
}

/// The values that a device has told, by cluster and attribute.
pub type Values<'a> = dyn Fn(u16, u16) -> Option<&'a AttributeValue> + 'a;

/// The state of an entity and its attributes. `None` as long as the device has
/// not told enough.
pub fn state(what: &What, value: &Values<'_>) -> Option<(String, Attributes)> {
    let on_off = |on: bool| if on { "on" } else { "off" }.to_owned();
    let mut attributes = Attributes::new();
    if let Some(class) = what.device_class() {
        attributes.insert("device_class".to_owned(), json!(class));
    }
    let state = match what {
        What::Button => {
            // Nobody has pressed it since the home has started.
            attributes.extend(button(None));
            "unknown".to_owned()
        }
        What::Switch => on_off(value(ON_OFF, FIRST)?.as_u64()? != 0),
        What::Light(kind) => {
            let on = value(ON_OFF, FIRST)?.as_u64()? != 0;
            attributes.extend(light(*kind, on, value));
            on_off(on)
        }
        What::Cover(cover) => with(covers::state(*cover, value), &mut attributes),
        What::Climate(kind) => with(climate::state(*kind, value), &mut attributes),
        What::Lock(lock) => with(locks::state(*lock, value), &mut attributes),
        What::Zone(_) => {
            let bits = value(IAS_ZONE, zone_attribute::ZONE_STATUS)?.as_u64()?;
            let status = ZoneStatus::from_bits(u16::try_from(bits).ok()?);
            attributes.insert("battery_low".to_owned(), json!(status.battery_low()));
            attributes.insert("tamper".to_owned(), json!(status.tamper()));
            // What each of the two alarms is depends on the kind of the zone
            // (ZCL revision 8, Table 8-5); that there is one does not.
            on_off(status.alarm1() || status.alarm2())
        }
        What::Occupancy => {
            let bits = value(OCCUPANCY, FIRST)?.as_u64()?;
            on_off(Occupancy::from_bits(u8::try_from(bits).ok()?).occupied())
        }
        What::Temperature | What::Humidity | What::Illuminance | What::Battery => {
            let attribute = if *what == What::Battery {
                BATTERY
            } else {
                FIRST
            };
            let told = value(what.cluster(), attribute)?;
            if let Some((unit, _, class)) = what.measures() {
                attributes.insert("unit_of_measurement".to_owned(), json!(unit));
                attributes.insert("device_class".to_owned(), json!(class));
                attributes.insert("state_class".to_owned(), json!("measurement"));
            }
            measured(what, told).unwrap_or_else(|| "unknown".to_owned())
        }
    };
    Some((state, attributes))
}

/// The state, with its attributes besides those that are there.
fn with((state, more): (String, Attributes), attributes: &mut Attributes) -> String {
    attributes.extend(more);
    state
}

/// The number in a value, in the unit of the home. `None` if the device says
/// that it has none.
fn measured(what: &What, told: &AttributeValue) -> Option<String> {
    let small = |value: u64| u32::try_from(value).ok().map(f64::from);
    Some(match what {
        // Hundredths of a degree (4.4.2.2.1.1).
        What::Temperature => {
            let value = i32::try_from(told.as_i64()?).ok()?;
            decimal(f64::from(value) / 100.0)
        }
        // Hundredths of a percent (4.7.2.1.1).
        What::Humidity => decimal(small(told.as_u64()?)? / 100.0),
        // 10000 times the logarithm of the lux, and 1; 0 is too dark to be
        // measured (4.2.2.2.1).
        What::Illuminance => match small(told.as_u64()?)? {
            0.0 => "0".to_owned(),
            value => format!("{:.0}", 10_f64.powf((value - 1.0) / 10_000.0)),
        },
        // Halves of a percent (3.3.2.2.3.2).
        _ => decimal(small(told.as_u64()?)? / 2.0),
    })
}

/// A number with as many digits behind the point as it has.
fn decimal(value: f64) -> String {
    format!("{value}")
}

/// The attributes of a light (`state_attributes` and `capability_attributes`,
/// `components/light/__init__.py`). What is not known is `null`, and so is
/// everything of a light that is off.
fn light(kind: LightKind, on: bool, value: &Values<'_>) -> Attributes {
    let number = |cluster, attribute| {
        value(cluster, attribute)
            .filter(|_| on)
            .and_then(AttributeValue::as_u64)
    };
    let mut modes = Vec::new();
    if let Some(colour) = kind.colour {
        if colour.has_temperature() {
            modes.push("color_temp");
        }
        modes.extend(kind.colours());
    }
    if modes.is_empty() {
        modes.push(if kind.dims { "brightness" } else { "onoff" });
    }
    let mode = match modes.as_slice() {
        [only] => Some(*only),
        // `ColorMode`: 2 is a temperature, 0 and 1 are colours (5.2.2.2.1.9).
        _ => number(COLOUR, colour_attribute::COLOR_MODE).and_then(|mode| {
            if mode == 2 {
                Some("color_temp")
            } else {
                kind.colours()
            }
        }),
    };
    let mode = mode.filter(|_| on);
    let mut attributes = Attributes::from([
        ("supported_color_modes".to_owned(), json!(modes)),
        ("supported_features".to_owned(), json!(kind.features())),
        ("color_mode".to_owned(), json!(mode)),
    ]);
    if kind.dims {
        let level = number(LEVEL, FIRST).and_then(|level| u8::try_from(level).ok());
        attributes.insert("brightness".to_owned(), json!(level.map(brightness)));
    }
    let Some(colour) = kind.colour else {
        return attributes;
    };
    let mut kelvin = None;
    if colour.has_temperature() {
        let in_kelvin = |mired| u32::try_from(1_000_000_u64.checked_div(mired)?).ok();
        kelvin = number(COLOUR, colour_attribute::COLOR_TEMPERATURE_MIREDS)
            .filter(|_| mode == Some("color_temp"))
            .and_then(in_kelvin);
        for (name, kelvin) in [
            ("min_color_temp_kelvin", in_kelvin(colour.warmest.into())),
            ("max_color_temp_kelvin", in_kelvin(colour.coldest.into())),
            ("color_temp_kelvin", kelvin),
        ] {
            attributes.insert(name.to_owned(), json!(kelvin));
        }
    }
    if colour.has_loop() {
        let is_looping = number(COLOUR, colour_attribute::COLOR_LOOP_ACTIVE);
        let effect = is_looping.map(|is| if is == 1 { EFFECT_LOOP } else { EFFECT_OFF });
        attributes.insert("effect_list".to_owned(), json!([EFFECT_OFF, EFFECT_LOOP]));
        attributes.insert("effect".to_owned(), json!(effect));
    }
    let part = |attribute| {
        let value = u16::try_from(number(COLOUR, attribute)?).ok()?;
        Some(f64::from(value))
    };
    let shown = match mode {
        Some("color_temp") => kelvin.map(|kelvin| Shown::hs(color::kelvin_to_hs(kelvin))),
        // 254 is the whole circle and all of the saturation (5.2.2.2.1.1).
        Some("hs") => part(colour_attribute::CURRENT_HUE)
            .zip(part(colour_attribute::CURRENT_SATURATION))
            .map(|(hue, saturation)| {
                Shown::hs((
                    rounded(hue / 254.0 * 360.0, 1000.0),
                    rounded(saturation / 254.0 * 100.0, 1000.0),
                ))
            }),
        // 65536 is 1 (5.2.2.2.1.4), and nobody sees the fifth digit.
        Some("xy") => part(colour_attribute::CURRENT_X)
            .zip(part(colour_attribute::CURRENT_Y))
            .map(|(x, y)| {
                Shown::xy((
                    rounded(x / 65_536.0, 10_000.0),
                    rounded(y / 65_536.0, 10_000.0),
                ))
            }),
        _ => None,
    };
    for (name, value) in [
        ("hs_color", json!(shown.as_ref().map(|shown| shown.hs))),
        ("rgb_color", json!(shown.as_ref().map(|shown| shown.rgb))),
        ("xy_color", json!(shown.as_ref().map(|shown| shown.xy))),
    ] {
        attributes.insert(name.to_owned(), value);
    }
    attributes
}

/// A colour in all the ways a light tells it.
struct Shown {
    hs: (f64, f64),
    rgb: (u8, u8, u8),
    xy: (f64, f64),
}

impl Shown {
    fn hs(hs: (f64, f64)) -> Self {
        Self {
            hs,
            rgb: color::hs_to_rgb(hs.0, hs.1),
            xy: color::hs_to_xy(hs.0, hs.1),
        }
    }

    fn xy(xy: (f64, f64)) -> Self {
        Self {
            hs: color::xy_to_hs(xy.0, xy.1),
            rgb: color::xy_to_rgb(xy.0, xy.1),
            xy,
        }
    }
}

fn rounded(value: f64, parts: f64) -> f64 {
    (value * parts).round() / parts
}

impl LightKind {
    /// The mode in which it takes colours. If it has two, the one that names
    /// every colour.
    fn colours(self) -> Option<&'static str> {
        let colour = self.colour?;
        if colour.has_xy() {
            Some("xy")
        } else {
            colour.has_hs().then_some("hs")
        }
    }

    /// What it can do besides, as `supported_features` has it.
    fn features(self) -> u32 {
        let has_loop = self.colour.is_some_and(Colour::has_loop);
        let fades = self.dims || self.colour.is_some();
        [
            (has_loop, EFFECT),
            (self.flashes, FLASH),
            (fades, TRANSITION),
        ]
        .iter()
        .filter_map(|(can, feature)| can.then_some(feature))
        .sum()
    }
}

/// A level of 1 to 254 as a brightness of 1 to 255.
pub fn brightness(level: u8) -> u8 {
    scaled(level, 254, 255)
}

/// A brightness of 1 to 255 as a level of 2 to 254. A lamp that is brought to
/// its lowest level, 1, by a command that also switches it on goes off instead
/// (ZCL revision 8, 3.10.2.1.2), and that is not what somebody wants who asks
/// for a little light.
pub fn level(brightness: u8) -> u8 {
    scaled(brightness, 255, 254).max(2)
}

fn scaled(value: u8, from: u16, to: u16) -> u8 {
    let scaled = (u16::from(value).min(from) * to + from / 2) / from;
    u8::try_from(scaled).unwrap_or(u8::MAX).max(1)
}

/// What somebody has done to a button.
pub struct Pressed {
    pub event_type: &'static str,
    pub scene: Option<u8>,
}

/// The attributes of a button, with what was done to it last.
pub fn button(pressed: Option<&Pressed>) -> Attributes {
    let mut attributes = Attributes::from([
        ("event_types".to_owned(), json!(EVENT_TYPES)),
        ("device_class".to_owned(), json!("button")),
        (
            "event_type".to_owned(),
            json!(pressed.map(|pressed| pressed.event_type)),
        ),
    ]);
    if let Some(scene) = pressed.and_then(|pressed| pressed.scene) {
        attributes.insert("scene".to_owned(), json!(scene));
    }
    attributes
}

/// What a command of a button means. `None` for one that means nothing here.
pub fn pressed(cluster: u16, command: u8, payload: &[u8]) -> Option<Pressed> {
    let mut scene = None;
    let event_type = match cluster {
        ON_OFF => match OnOffCommand::parse(command, payload).ok()? {
            OnOffCommand::Off | OnOffCommand::OffWithEffect { .. } => "off",
            OnOffCommand::Toggle => "toggle",
            _ => "on",
        },
        LEVEL => match LevelCommand::parse(command, payload).ok()? {
            LevelCommand::Move {
                mode: MoveMode::Up, ..
            } => "move_up",
            LevelCommand::Move { .. } => "move_down",
            LevelCommand::Step {
                mode: StepMode::Up, ..
            } => "step_up",
            LevelCommand::Step { .. } => "step_down",
            LevelCommand::Stop { .. } => "stop",
            LevelCommand::MoveToLevel { .. } => return None,
        },
        // Recall Scene: group and scene (3.7.2.4.7).
        SCENES => match (command, payload) {
            (0x05, [_, _, number, ..]) => {
                scene = Some(*number);
                "scene"
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(Pressed { event_type, scene })
}

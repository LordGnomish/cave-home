// SPDX-License-Identifier: Apache-2.0
//! From the tree of the text to the things in the house.
//!
//! The fields, their limits and what a missing one means are those of
//! `components/knx/schema.py` and `validation.py` of Home Assistant (Apache-2.0),
//! in the release that `parity.manifest.toml` names.

use super::problem::{Expected, Note, NoteKind, Part, Problem, ProblemKind, ThingName};
use super::thing::{
    Climate, Colors, Cover, Dimmer, Entity, Groups, Kind, Light, Sync, White, WhiteForm,
};
use super::yaml::{Field, Node, Value};
use super::{Installation, MAX_PROBLEMS, cut};
use crate::GroupAddress;
use crate::dpt::dpt20::{ControllerMode, OperationMode};
use crate::value::ValueType;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::Duration;

const PARTS: [Part; 7] = [
    Part::Light,
    Part::Switch,
    Part::Cover,
    Part::Climate,
    Part::Sensor,
    Part::BinarySensor,
    Part::Scene,
];

/// What else there can be in `knx:`.
const PARTS_NOT_YET: [&str; 12] = [
    "button", "date", "datetime", "event", "expose", "fan", "notify", "number", "select", "text",
    "time", "weather",
];

/// What older versions of Home Assistant had there: how to reach the bus.
const CONNECTION: [&str; 9] = [
    "tunneling",
    "tunneling_tcp",
    "routing",
    "individual_address",
    "multicast_group",
    "multicast_port",
    "rate_limit",
    "state_updater",
    "local_ip",
];

/// What becomes of a field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Taken,
    NotYet,
    NoEffect,
}

/// The fields of every kind.
const COMMON: [(&str, Use); 5] = [
    ("name", Use::Taken),
    ("entity_category", Use::NoEffect),
    // What there is to say about it depends on the other things.
    ("unique_id", Use::Taken),
    ("default_entity_id", Use::NotYet),
    ("device", Use::NotYet),
];

/// `EntityCategory` in `const.py`. What only tells something has no settings.
const CATEGORIES: &[&str] = &["config", "diagnostic"];
const CATEGORIES_OF_SENSORS: &[&str] = &["diagnostic"];

const CLIMATE: [(&str, Use); 42] = {
    use Use::{NotYet, Taken};
    [
        ("temperature_address", Taken),
        ("target_temperature_address", Taken),
        ("target_temperature_state_address", Taken),
        ("setpoint_shift_address", Taken),
        ("setpoint_shift_state_address", Taken),
        ("setpoint_shift_mode", Taken),
        ("setpoint_shift_min", Taken),
        ("setpoint_shift_max", Taken),
        ("temperature_step", Taken),
        ("min_temp", Taken),
        ("max_temp", Taken),
        ("operation_mode_address", Taken),
        ("operation_mode_state_address", Taken),
        ("operation_mode_comfort_address", Taken),
        ("operation_mode_night_address", Taken),
        ("operation_mode_standby_address", Taken),
        ("operation_mode_frost_protection_address", Taken),
        ("operation_modes", Taken),
        ("controller_status_address", Taken),
        ("controller_status_state_address", Taken),
        ("controller_mode_address", Taken),
        ("controller_mode_state_address", Taken),
        ("controller_modes", Taken),
        ("heat_cool_address", Taken),
        ("heat_cool_state_address", Taken),
        ("default_controller_mode", Taken),
        ("on_off_address", Taken),
        ("on_off_state_address", Taken),
        ("on_off_invert", Taken),
        ("active_state_address", Taken),
        ("command_value_state_address", Taken),
        ("humidity_state_address", Taken),
        ("sync_state", Taken),
        ("fan_speed_address", NotYet),
        ("fan_speed_state_address", NotYet),
        ("fan_max_step", NotYet),
        ("fan_speed_mode", NotYet),
        ("fan_zero_mode", NotYet),
        ("swing_address", NotYet),
        ("swing_state_address", NotYet),
        ("swing_horizontal_address", NotYet),
        ("swing_horizontal_state_address", NotYet),
    ]
};

const fn fields(part: Part) -> &'static [(&'static str, Use)] {
    use Use::{NotYet, Taken};
    match part {
        Part::Light => &[
            ("address", Taken),
            ("state_address", Taken),
            ("brightness_address", Taken),
            ("brightness_state_address", Taken),
            ("individual_colors", Taken),
            ("color_address", Taken),
            ("color_state_address", Taken),
            ("color_temperature_address", Taken),
            ("color_temperature_state_address", Taken),
            ("color_temperature_mode", Taken),
            ("hue_address", Taken),
            ("hue_state_address", Taken),
            ("saturation_address", Taken),
            ("saturation_state_address", Taken),
            ("rgbw_address", Taken),
            ("rgbw_state_address", Taken),
            ("xyy_address", Taken),
            ("xyy_state_address", Taken),
            ("min_kelvin", Taken),
            ("max_kelvin", Taken),
            ("sync_state", Taken),
        ],
        Part::Switch => &[
            ("address", Taken),
            ("state_address", Taken),
            ("invert", Taken),
            ("respond_to_read", Taken),
            ("device_class", Taken),
            ("sync_state", Taken),
        ],
        Part::Cover => &[
            ("move_long_address", Taken),
            ("move_short_address", Taken),
            ("stop_address", Taken),
            ("position_address", Taken),
            ("position_state_address", Taken),
            ("angle_address", Taken),
            ("angle_state_address", Taken),
            ("travelling_time_down", Taken),
            ("travelling_time_up", Taken),
            ("invert_updown", Taken),
            ("invert_position", Taken),
            ("invert_angle", Taken),
            ("device_class", Taken),
            ("sync_state", Taken),
        ],
        Part::Climate => &CLIMATE,
        Part::Sensor => &[
            ("state_address", Taken),
            ("type", Taken),
            ("sync_state", Taken),
            ("device_class", Taken),
            ("state_class", Taken),
            ("unit_of_measurement", Taken),
            ("always_callback", NotYet),
        ],
        Part::BinarySensor => &[
            ("state_address", Taken),
            ("invert", Taken),
            ("sync_state", Taken),
            ("reset_after", Taken),
            ("device_class", Taken),
            ("ignore_internal_state", NotYet),
            ("context_timeout", NotYet),
        ],
        Part::Scene => &[("address", Taken), ("scene_number", Taken)],
    }
}

/// `SwitchDeviceClass` in `components/switch/__init__.py`.
const SWITCH_CLASSES: &[&str] = &["outlet", "switch"];
/// `CoverDeviceClass` in `components/cover/const.py`.
const COVER_CLASSES: &[&str] = &[
    "awning", "blind", "curtain", "damper", "door", "garage", "gate", "shade", "shutter", "window",
];
/// `BinarySensorDeviceClass` in `components/binary_sensor/__init__.py`.
const BINARY_CLASSES: &[&str] = &[
    "battery",
    "battery_charging",
    "carbon_monoxide",
    "cold",
    "connectivity",
    "door",
    "garage_door",
    "gas",
    "glass_break",
    "heat",
    "light",
    "lock",
    "moisture",
    "motion",
    "moving",
    "occupancy",
    "opening",
    "plug",
    "power",
    "presence",
    "problem",
    "running",
    "safety",
    "smoke",
    "sound",
    "tamper",
    "update",
    "vibration",
    "window",
];
/// `SensorDeviceClass` in `components/sensor/const.py`.
const SENSOR_CLASSES: &[&str] = &[
    "date",
    "enum",
    "timestamp",
    "uptime",
    "absolute_humidity",
    "apparent_power",
    "aqi",
    "area",
    "atmospheric_pressure",
    "battery",
    "blood_glucose_concentration",
    "carbon_monoxide",
    "carbon_dioxide",
    "conductivity",
    "current",
    "data_rate",
    "data_size",
    "distance",
    "duration",
    "energy",
    "energy_distance",
    "energy_storage",
    "frequency",
    "gas",
    "humidity",
    "illuminance",
    "irradiance",
    "moisture",
    "monetary",
    "nitrogen_dioxide",
    "nitrogen_monoxide",
    "nitrous_oxide",
    "ozone",
    "ph",
    "pm1",
    "pm10",
    "pm25",
    "pm4",
    "power_factor",
    "power",
    "precipitation",
    "precipitation_intensity",
    "pressure",
    "radon",
    "reactive_energy",
    "reactive_power",
    "signal_strength",
    "sound_pressure",
    "speed",
    "sulphur_dioxide",
    "temperature",
    "temperature_delta",
    "volatile_organic_compounds",
    "volatile_organic_compounds_parts",
    "voltage",
    "volume",
    "volume_storage",
    "volume_flow_rate",
    "water",
    "weight",
    "wind_direction",
    "wind_speed",
];
/// `SensorStateClass` in the same file.
const STATE_CLASSES: &[&str] = &[
    "measurement",
    "measurement_angle",
    "total",
    "total_increasing",
];
/// `ColorTempModes` in `components/knx/const.py`.
const WHITE_FORMS: [&str; 3] = ["absolute", "absolute_float", "relative"];
/// `HVACMode` in `components/climate/const.py`.
const HVAC_MODES: &[&str] = &[
    "off",
    "heat",
    "cool",
    "heat_cool",
    "auto",
    "dry",
    "fan_only",
];
const OPERATION_MODES: &[&str] = &[
    "auto",
    "comfort",
    "standby",
    "economy",
    "building_protection",
];

impl OperationMode {
    /// What Home Assistant calls it.
    pub(crate) const fn word(self) -> &'static str {
        OPERATION_MODES[self as usize]
    }
}

/// The words for [`ControllerMode::ALL`], in its order.
const CONTROLLER_MODES: [&str; 19] = [
    "auto",
    "heat",
    "morning_warmup",
    "cool",
    "night_purge",
    "precool",
    "off",
    "test",
    "emergency_heat",
    "fan_only",
    "free_cool",
    "ice",
    "maximum_heating_mode",
    "economic_heat_cool_mode",
    "dehumidification",
    "calibration_mode",
    "emergency_cool_mode",
    "emergency_steam_mode",
    "nodem",
];

/// Reads the things one after the other and collects what there is to say.
#[derive(Default)]
pub struct Reader {
    problems: Vec<Problem>,
    house: Installation,
    /// The line of the first thing at each address, and whether it has a `unique_id`.
    seen: HashMap<(Part, String), (usize, bool)>,
    /// What is being read.
    thing: Option<ThingName>,
}

/// The fields of one thing.
#[derive(Clone, Copy)]
struct Given<'n> {
    part: Part,
    line: usize,
    fields: &'n [Field],
}

impl<'n> Given<'n> {
    /// The field `name`, if it is there.
    fn get(self, name: &str) -> Option<&'n Field> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// The same, unless there is nothing behind it.
    fn some(self, name: &str) -> Option<&'n Field> {
        self.get(name)
            .filter(|field| !matches!(field.value.value, Value::Nothing))
    }
}

impl Reader {
    pub fn finish(mut self) -> Result<Installation, Vec<Problem>> {
        if self.problems.is_empty() {
            self.house.notes.sort_by_key(|note| note.line);
            return Ok(self.house);
        }
        self.problems.sort_by_key(|problem| problem.line);
        self.problems.truncate(MAX_PROBLEMS);
        Err(self.problems)
    }

    pub fn tell(&mut self, line: usize, kind: ProblemKind) {
        let thing = self.thing.clone();
        self.problems.push(Problem { line, thing, kind });
    }

    fn note(&mut self, line: usize, kind: NoteKind) {
        let thing = self.thing.clone();
        self.house.notes.push(Note { line, thing, kind });
    }

    /// The whole file.
    pub fn file(&mut self, root: &Node) {
        let fields = match &root.value {
            Value::Nothing => return,
            Value::Fields(fields) => fields,
            _ => return self.tell(root.line, ProblemKind::NoFields),
        };
        // With or without the line `knx:`.
        for field in fields {
            match &field.value.value {
                Value::Fields(parts) if field.name == "knx" => {
                    for part in parts {
                        self.part(part);
                    }
                }
                Value::Nothing if field.name == "knx" => {}
                _ if field.name == "knx" => self.tell(field.line, ProblemKind::NoFields),
                _ => self.part(field),
            }
        }
    }

    /// `light:` and what is below it.
    fn part(&mut self, field: &Field) {
        let word = field.name.as_str();
        if let Some(part) = PARTS.into_iter().find(|part| part.domain() == word) {
            return self.things(part, field);
        }
        let known = |words: &[&'static str]| words.iter().copied().find(|known| *known == word);
        if let Some(word) = known(&PARTS_NOT_YET) {
            self.note(field.line, NoteKind::PartNotYet(word));
        } else if let Some(field_name) = known(&CONNECTION) {
            self.note(field.line, NoteKind::Connection { field: field_name });
        } else {
            let words = PARTS.into_iter().map(Part::domain).chain(PARTS_NOT_YET);
            let kind = ProblemKind::UnknownPart {
                nearest: nearest(word, words),
                word: cut(word),
            };
            self.tell(field.line, kind);
        }
    }

    fn things(&mut self, part: Part, field: &Field) {
        let one = std::slice::from_ref(&field.value);
        let items = match &field.value.value {
            Value::Nothing => return,
            Value::List(items) => items,
            _ => one,
        };
        for (index, item) in items.iter().enumerate() {
            let Value::Fields(fields) = &item.value else {
                self.wrong(&field.name, item, Expected::Fields);
                continue;
            };
            let given = Given {
                part,
                line: item.line,
                fields,
            };
            self.thing = Some(ThingName {
                part,
                number: index + 1,
                name: name(given),
            });
            self.thing(given);
            self.thing = None;
        }
    }

    fn thing(&mut self, given: Given<'_>) {
        let Given { part, line, .. } = given;
        let before = self.problems.len();
        self.check_fields(given);
        if name(given).is_none() {
            self.missing(given, &["name"]);
        }
        self.category(given);
        let sync = match part {
            Part::Scene => Sync::Never,
            _ => self.sync(given),
        };
        let kind = match part {
            Part::Light => Some(self.light(given)),
            Part::Switch => Some(self.switch(given)),
            Part::Cover => Some(self.cover(given)),
            Part::Climate => Some(self.climate(given)),
            Part::Sensor => self.sensor(given),
            Part::BinarySensor => Some(self.binary_sensor(given)),
            Part::Scene => self.scene(given),
        };
        let (Some(kind), Some(name)) = (kind, full_name(given)) else {
            return;
        };
        if self.problems.len() > before {
            return;
        }
        let id = given.some("unique_id");
        match self.seen.entry((part, kind.unique_id())) {
            Entry::Vacant(free) => drop(free.insert((line, id.is_some()))),
            Entry::Occupied(taken) => {
                let (first_line, has_id) = *taken.get();
                return if id.is_some() || has_id {
                    self.note(line, NoteKind::SameAddress { part, first_line });
                } else {
                    self.tell(line, ProblemKind::SameAddress { part, first_line });
                };
            }
        }
        if let Some(id) = id {
            let field = "unique_id";
            self.note(id.line, NoteKind::FieldNotYet { field, part });
        }
        self.house.entities.push(Entity {
            line,
            place: super::in_the_file(line),
            name,
            sync,
            kind,
        });
    }

    /// The home does not show what somebody has things for, but it is one of two.
    fn category(&mut self, given: Given<'_>) {
        const NAME: &str = "entity_category";
        let words = match given.part {
            Part::Sensor | Part::BinarySensor => CATEGORIES_OF_SENSORS,
            _ => CATEGORIES,
        };
        if given
            .some(NAME)
            .is_some_and(|field| !is_empty(&field.value))
        {
            self.word(given, NAME, words);
        }
    }

    /// Say which fields there are not, or not yet.
    fn check_fields(&mut self, given: Given<'_>) {
        let part = given.part;
        for field in given.fields {
            let mut known = fields(part).iter().chain(&COMMON);
            let found = known.find(|(name, _)| *name == field.name);
            let is_off = match &field.value.value {
                Value::Text(text) => yes_or_no(text) == Some(false),
                _ => false,
            } || is_empty(&field.value);
            match found {
                Some((name, Use::NotYet)) if !is_off => {
                    self.note(field.line, NoteKind::FieldNotYet { field: name, part });
                }
                Some((name, Use::NoEffect)) if !is_off => {
                    self.note(field.line, NoteKind::NoEffect { field: name });
                }
                Some(_) => {}
                None => {
                    let names = fields(part).iter().chain(&COMMON).map(|(name, _)| *name);
                    self.unknown(field, part, names);
                }
            }
        }
    }

    fn unknown(
        &mut self,
        field: &Field,
        part: Part,
        names: impl IntoIterator<Item = &'static str>,
    ) {
        let kind = ProblemKind::UnknownField {
            nearest: nearest(&field.name, names),
            field: cut(&field.name),
            part,
        };
        self.tell(field.line, kind);
    }

    fn missing(&mut self, given: Given<'_>, fields: &'static [&'static str]) {
        let part = given.part;
        self.tell(given.line, ProblemKind::Missing { fields, part });
    }

    fn wrong(&mut self, field: &str, node: &Node, expected: Expected) {
        let field = cut(field);
        let kind = match &node.value {
            Value::Nothing => ProblemKind::Nothing { field },
            other => ProblemKind::WrongValue {
                field,
                expected,
                found: match other {
                    Value::Text(text) => format!("`{}`", cut(text)),
                    Value::List(_) => "a list".to_owned(),
                    _ => "fields".to_owned(),
                },
            },
        };
        self.tell(node.line, kind);
    }

    /// The text of the field `name`, if it is there.
    fn text<'n>(
        &mut self,
        given: Given<'n>,
        name: &str,
        expected: Expected,
    ) -> Option<(&'n str, &'n Node)> {
        let field = given.some(name)?;
        if let Value::Text(text) = &field.value.value {
            return Some((text.trim(), &field.value));
        }
        self.wrong(name, &field.value, expected);
        None
    }

    fn groups(&mut self, given: Given<'_>, name: &str) -> Groups {
        let Some(field) = given.get(name) else {
            return Groups::default();
        };
        let one = std::slice::from_ref(&field.value);
        let items = match &field.value.value {
            Value::List(items) if items.is_empty() => {
                let field = cut(name);
                self.tell(one[0].line, ProblemKind::Empty { field });
                return Groups::default();
            }
            Value::List(items) => items,
            _ => one,
        };
        let groups = items.iter().filter_map(|item| self.group(name, item));
        Groups(groups.collect())
    }

    fn group(&mut self, name: &str, node: &Node) -> Option<GroupAddress> {
        let Value::Text(text) = &node.value else {
            self.wrong(name, node, Expected::GroupAddress);
            return None;
        };
        // All of them are written in three parts from here on, as Home
        // Assistant does it.
        let group = GroupAddress::parse(text).map(|group| GroupAddress::from_raw(group.raw()));
        match group {
            Ok(group) if group.raw() != 0 => Some(group),
            _ => {
                let is_internal = text.trim_start().starts_with(['i', 'I'])
                    && text.trim_start()[1..].starts_with(['-', '_', ' ']);
                let text = cut(text);
                let kind = if is_internal {
                    ProblemKind::InternalAddress { text }
                } else {
                    ProblemKind::GroupAddress { text }
                };
                self.tell(node.line, kind);
                None
            }
        }
    }

    /// A field for addresses that has to be there.
    fn needed(&mut self, given: Given<'_>, names: &'static [&'static str]) {
        if names.iter().all(|name| given.get(name).is_none()) {
            self.missing(given, names);
        }
    }

    fn flag(&mut self, given: Given<'_>, name: &str) -> bool {
        let Some((text, node)) = self.text(given, name, Expected::TrueOrFalse) else {
            return false;
        };
        yes_or_no(text).unwrap_or_else(|| {
            self.wrong(name, node, Expected::TrueOrFalse);
            false
        })
    }

    fn number(&mut self, given: Given<'_>, name: &str, expected: Expected) -> Option<f64> {
        let (text, node) = self.text(given, name, expected)?;
        let number = text.parse::<f64>().ok().filter(|number| {
            number.is_finite()
                && match expected {
                    Expected::Positive => *number >= 0.0,
                    Expected::From(least, most) => (least..=most).contains(number),
                    Expected::WholeFrom(least, most) => text
                        .parse()
                        .is_ok_and(|whole| (least..=most).contains(&whole)),
                    _ => true,
                }
        });
        if number.is_none() {
            self.wrong(name, node, expected);
        }
        number
    }

    fn seconds(&mut self, given: Given<'_>, name: &str) -> Option<Duration> {
        let seconds = self.number(given, name, Expected::Positive)?;
        let duration = Duration::try_from_secs_f64(seconds).ok();
        // Nothing in a house takes a year.
        let duration = duration.filter(|time| time.as_secs() < 365 * 24 * 60 * 60);
        if let (None, Some(field)) = (duration, given.get(name)) {
            self.wrong(name, &field.value, Expected::Positive);
        }
        duration
    }

    /// One of `words`, in small letters or not.
    fn word(
        &mut self,
        given: Given<'_>,
        name: &str,
        words: &'static [&'static str],
    ) -> Option<&'static str> {
        let (text, node) = self.text(given, name, Expected::Text)?;
        let word = text.to_lowercase();
        let found = words.iter().copied().find(|known| *known == word);
        if found.is_none() {
            // A list nobody reads to its end is not told.
            let told = if words.len() > 12 { &[] } else { words };
            self.wrong_word(name, node.line, text, told, words);
        }
        found
    }

    fn wrong_word(
        &mut self,
        name: &str,
        line: usize,
        word: &str,
        told: &'static [&'static str],
        all: &[&'static str],
    ) {
        let kind = ProblemKind::WrongWord {
            field: cut(name),
            nearest: nearest(word, all.iter().copied()),
            word: cut(word),
            words: told,
        };
        self.tell(line, kind);
    }

    fn sync(&mut self, given: Given<'_>) -> Sync {
        // What takes commands needs no address for its state.
        let or_never = matches!(given.part, Part::Sensor | Part::BinarySensor);
        let expected = Expected::SyncState { or_never };
        let Some((text, node)) = self.text(given, "sync_state", expected) else {
            return Sync::DEFAULT;
        };
        let sync = sync(text).filter(|sync| or_never || *sync != Sync::Never);
        sync.unwrap_or_else(|| {
            self.wrong("sync_state", node, expected);
            Sync::DEFAULT
        })
    }

    fn light(&mut self, given: Given<'_>) -> Kind {
        if given.some("individual_colors").is_none() {
            self.needed(given, &["address"]);
        }
        Kind::Light(Box::new(Light {
            address: self.groups(given, "address"),
            state: self.groups(given, "state_address"),
            brightness: self.groups(given, "brightness_address"),
            brightness_state: self.groups(given, "brightness_state_address"),
            white: self.white(given),
            colors: self.colors(given),
        }))
    }

    fn white(&mut self, given: Given<'_>) -> Option<White> {
        /// What the numbers on the bus can say.
        const MOST: u16 = u16::MAX;
        const USUAL: (u16, u16) = (2700, 6000);
        let form = self.word(given, "color_temperature_mode", &WHITE_FORMS);
        let form = match form {
            Some("absolute_float") => WhiteForm::Decimal,
            Some("relative") => WhiteForm::Part,
            _ => WhiteForm::Whole,
        };
        let mut kelvin = |name, least: u16, most: u16| {
            let expected = Expected::WholeFrom(least.into(), most.into());
            let number = self.number(given, name, expected)?;
            Some(number as u16)
        };
        // Without the second one, the first is below what is usual for it.
        let most_for_least = if given.some("max_kelvin").is_some() {
            MOST
        } else {
            USUAL.1 - 1
        };
        let least = kelvin("min_kelvin", 1, most_for_least).unwrap_or(USUAL.0);
        let most = kelvin("max_kelvin", least.saturating_add(1), MOST).unwrap_or(USUAL.1);
        let white = White {
            address: self.groups(given, "color_temperature_address"),
            state: self.groups(given, "color_temperature_state_address"),
            form,
            least,
            most,
        };
        (!(white.address.is_empty() && white.state.is_empty())).then_some(white)
    }

    fn colors(&mut self, given: Given<'_>) -> Option<Colors> {
        const KINDS: [&str; 5] = [
            "individual_colors",
            "color_address",
            "rgbw_address",
            "xyy_address",
            "hue_address",
        ];
        const STATES: [&str; 4] = [
            "color_state_address",
            "rgbw_state_address",
            "xyy_state_address",
            "hue_state_address",
        ];
        const HUE: [&str; 3] = [
            "hue_state_address",
            "saturation_address",
            "saturation_state_address",
        ];
        // The first one in the file, and whatever comes after it.
        let kind = |field: &Field| {
            let name = field.name.as_str();
            let state = STATES.iter().position(|state| *state == name);
            let hue = HUE.contains(&name).then_some(KINDS.len() - 1);
            let of = KINDS.iter().position(|kind| *kind == name);
            of.or_else(|| state.map(|state| state + 1)).or(hue)
        };
        let kinds = given.fields.iter();
        let mut kinds = kinds.filter_map(|field| Some((kind(field)?, field)));
        let (first, field) = kinds.next()?;
        if let Some((_, second)) = kinds.find(|(kind, _)| *kind != first) {
            let part = given.part;
            let fields = &KINDS;
            self.tell(second.line, ProblemKind::OnlyOne { fields, part });
            return None;
        }
        let mut two = |address, state| (self.groups(given, address), self.groups(given, state));
        Some(match KINDS[first] {
            "color_address" => {
                let (address, state) = two("color_address", "color_state_address");
                Colors::Rgb { address, state }
            }
            "rgbw_address" => {
                let (address, state) = two("rgbw_address", "rgbw_state_address");
                Colors::Rgbw { address, state }
            }
            "xyy_address" => {
                let (address, state) = two("xyy_address", "xyy_state_address");
                Colors::Xyy { address, state }
            }
            "hue_address" => {
                let (hue, hue_state) = two("hue_address", "hue_state_address");
                let (saturation, saturation_state) =
                    two("saturation_address", "saturation_state_address");
                self.needed(given, &["hue_address"]);
                self.needed(given, &["saturation_address"]);
                self.needed(given, &["brightness_address"]);
                Colors::HueAndSaturation {
                    hue,
                    hue_state,
                    saturation,
                    saturation_state,
                }
            }
            _ => Colors::Each(self.dimmers(&field.value)?),
        })
    }

    /// The fields of `individual_colors`.
    fn dimmers(&mut self, node: &Node) -> Option<Vec<Dimmer>> {
        const NAMES: [&str; 4] = ["red", "green", "blue", "white"];
        const FIELDS: [&str; 4] = [
            "address",
            "state_address",
            "brightness_address",
            "brightness_state_address",
        ];
        let part = Part::Light;
        let Value::Fields(fields) = &node.value else {
            self.wrong("individual_colors", node, Expected::Fields);
            return None;
        };
        let line = node.line;
        let all = Given { part, line, fields };
        for field in fields {
            if !NAMES.contains(&field.name.as_str()) {
                self.unknown(field, part, NAMES);
            }
        }
        let mut dimmers = Vec::new();
        for name in NAMES {
            let Some(field) = all.some(name) else {
                match name {
                    "red" => self.missing(all, &["red"]),
                    "green" => self.missing(all, &["green"]),
                    "blue" => self.missing(all, &["blue"]),
                    _ => {}
                }
                continue;
            };
            let Value::Fields(fields) = &field.value.value else {
                self.wrong(name, &field.value, Expected::Fields);
                continue;
            };
            let line = field.value.line;
            let given = Given { part, line, fields };
            self.needed(given, &["brightness_address"]);
            for field in fields {
                if !FIELDS.contains(&field.name.as_str()) {
                    self.unknown(field, part, FIELDS);
                }
            }
            dimmers.push(Dimmer {
                address: self.groups(given, "address"),
                state: self.groups(given, "state_address"),
                brightness: self.groups(given, "brightness_address"),
                brightness_state: self.groups(given, "brightness_state_address"),
            });
        }
        Some(dimmers)
    }

    fn switch(&mut self, given: Given<'_>) -> Kind {
        self.needed(given, &["address"]);
        Kind::Switch {
            address: self.groups(given, "address"),
            state: self.groups(given, "state_address"),
            invert: self.flag(given, "invert"),
            answers: self.flag(given, "respond_to_read"),
            device_class: self.word(given, "device_class", SWITCH_CLASSES),
        }
    }

    fn cover(&mut self, given: Given<'_>) -> Kind {
        /// What a blind takes if nobody has measured it.
        const TIME: Duration = Duration::from_secs(25);
        self.needed(given, &["move_long_address", "position_address"]);
        Kind::Cover(Box::new(Cover {
            long: self.groups(given, "move_long_address"),
            short: self.groups(given, "move_short_address"),
            stop: self.groups(given, "stop_address"),
            position: self.groups(given, "position_address"),
            position_state: self.groups(given, "position_state_address"),
            angle: self.groups(given, "angle_address"),
            angle_state: self.groups(given, "angle_state_address"),
            time_down: self.seconds(given, "travelling_time_down").unwrap_or(TIME),
            time_up: self.seconds(given, "travelling_time_up").unwrap_or(TIME),
            invert_updown: self.flag(given, "invert_updown"),
            invert_position: self.flag(given, "invert_position"),
            invert_angle: self.flag(given, "invert_angle"),
            device_class: self.word(given, "device_class", COVER_CLASSES),
        }))
    }

    fn climate(&mut self, given: Given<'_>) -> Kind {
        self.needed(given, &["temperature_address"]);
        self.needed(given, &["target_temperature_state_address"]);
        let shift = ["setpoint_shift_address", "setpoint_shift_state_address"];
        if shift.iter().any(|name| given.get(name).is_some()) {
            self.needed(given, &["setpoint_shift_address"]);
            self.needed(given, &["setpoint_shift_state_address"]);
        }
        let shift_mode = self.word(given, "setpoint_shift_mode", &["dpt6010", "dpt9002"]);
        let down = Expected::WholeFrom(-32, 0);
        let up = Expected::WholeFrom(0, 32);
        let step = Expected::From(0.0, 2.0);
        Kind::Climate(Box::new(Climate {
            temperature: self.groups(given, "temperature_address"),
            target: self.groups(given, "target_temperature_address"),
            target_state: self.groups(given, "target_temperature_state_address"),
            shift: self.groups(given, "setpoint_shift_address"),
            shift_state: self.groups(given, "setpoint_shift_state_address"),
            shift_is_temperature: shift_mode.map(|mode| mode == "dpt9002"),
            shift_min: self
                .number(given, "setpoint_shift_min", down)
                .unwrap_or(-6.0),
            shift_max: self.number(given, "setpoint_shift_max", up).unwrap_or(6.0),
            step: self.number(given, "temperature_step", step).unwrap_or(0.1),
            min_temp: self.number(given, "min_temp", Expected::Number),
            max_temp: self.number(given, "max_temp", Expected::Number),
            operation_mode: self.groups(given, "operation_mode_address"),
            operation_mode_state: self.groups(given, "operation_mode_state_address"),
            comfort: self.groups(given, "operation_mode_comfort_address"),
            standby: self.groups(given, "operation_mode_standby_address"),
            economy: self.groups(given, "operation_mode_night_address"),
            protection: self.groups(given, "operation_mode_frost_protection_address"),
            operation_modes: self.modes(
                given,
                "operation_modes",
                &OPERATION_MODES
                    .iter()
                    .copied()
                    .zip(OperationMode::ALL)
                    .collect::<Vec<_>>(),
            ),
            status: self.groups(given, "controller_status_address"),
            status_state: self.groups(given, "controller_status_state_address"),
            controller_mode: self.groups(given, "controller_mode_address"),
            controller_mode_state: self.groups(given, "controller_mode_state_address"),
            heat_cool: self.groups(given, "heat_cool_address"),
            heat_cool_state: self.groups(given, "heat_cool_state_address"),
            controller_modes: self.modes(
                given,
                "controller_modes",
                &CONTROLLER_MODES
                    .into_iter()
                    .zip(ControllerMode::ALL)
                    .collect::<Vec<_>>(),
            ),
            default_mode: self
                .word(given, "default_controller_mode", HVAC_MODES)
                .unwrap_or("heat"),
            on_off: self.groups(given, "on_off_address"),
            on_off_state: self.groups(given, "on_off_state_address"),
            on_off_invert: self.flag(given, "on_off_invert"),
            active: self.groups(given, "active_state_address"),
            valve: self.groups(given, "command_value_state_address"),
            humidity: self.groups(given, "humidity_state_address"),
        }))
    }

    /// A list of modes by their words, or by the older ones.
    fn modes<T: Copy>(
        &mut self,
        given: Given<'_>,
        name: &str,
        all: &[(&'static str, T)],
    ) -> Option<Vec<T>> {
        let field = given.some(name)?;
        let one = std::slice::from_ref(&field.value);
        let items = match &field.value.value {
            Value::List(items) => items,
            _ => one,
        };
        let mut modes = Vec::new();
        for item in items {
            let Value::Text(text) = &item.value else {
                self.wrong(name, item, Expected::Text);
                continue;
            };
            let word = text.trim().to_lowercase().replace(' ', "_");
            let word = match word.as_str() {
                "night" => "economy",
                "frost_protection" => "building_protection",
                "dry" => "dehumidification",
                other => other,
            };
            if let Some((_, mode)) = all.iter().find(|(known, _)| *known == word) {
                modes.push(*mode);
            } else {
                let words: Vec<&'static str> = all.iter().map(|(known, _)| *known).collect();
                let told = if words == OPERATION_MODES {
                    OPERATION_MODES
                } else {
                    &[]
                };
                self.wrong_word(name, item.line, text, told, &words);
            }
        }
        Some(modes)
    }

    fn sensor(&mut self, given: Given<'_>) -> Option<Kind> {
        self.needed(given, &["state_address"]);
        let state = self.groups(given, "state_address");
        let unit = self.text(given, "unit_of_measurement", Expected::Text);
        let unit = unit.map(|(text, _)| text.to_owned());
        let device_class = self.word(given, "device_class", SENSOR_CLASSES);
        let state_class = self.word(given, "state_class", STATE_CLASSES);
        self.needed(given, &["type"]);
        let (text, node) = self.text(given, "type", Expected::Text)?;
        let Some(value) = ValueType::named(text) else {
            let names: Vec<&'static str> = ValueType::names().collect();
            self.wrong_word("type", node.line, text, &[], &names);
            return None;
        };
        Some(Kind::Sensor {
            state,
            value,
            unit: unit.or_else(|| value.unit.map(str::to_owned)),
            device_class: device_class.or(value.device_class),
            state_class: state_class.or(value.state_class),
        })
    }

    fn binary_sensor(&mut self, given: Given<'_>) -> Kind {
        self.needed(given, &["state_address"]);
        Kind::BinarySensor {
            state: self.groups(given, "state_address"),
            invert: self.flag(given, "invert"),
            reset_after: self.seconds(given, "reset_after"),
            device_class: self.word(given, "device_class", BINARY_CLASSES),
        }
    }

    fn scene(&mut self, given: Given<'_>) -> Option<Kind> {
        self.needed(given, &["address"]);
        self.needed(given, &["scene_number"]);
        let address = self.groups(given, "address");
        let number = self.number(given, "scene_number", Expected::WholeFrom(1, 64))?;
        let number = (1..=64).find(|whole| f64::from(*whole) >= number)?;
        Some(Kind::Scene { address, number })
    }
}

/// The name of a thing, or that of its device, if there is something in it.
fn full_name(given: Given<'_>) -> Option<String> {
    let name = |given: Given<'_>| match &given.get("name")?.value.value {
        Value::Text(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    };
    name(given).or_else(|| match &given.get("device")?.value.value {
        Value::Fields(fields) => name(Given { fields, ..given }),
        _ => None,
    })
}

/// Whether there is nothing behind a field, or a text with nothing in it.
fn is_empty(node: &Node) -> bool {
    match &node.value {
        Value::Nothing => true,
        Value::Text(text) => text.trim().is_empty(),
        _ => false,
    }
}

/// The same for a message.
fn name(given: Given<'_>) -> Option<String> {
    full_name(given).map(|name| cut(&name))
}

/// The words for yes and no that Home Assistant takes (`cv.boolean`).
fn yes_or_no(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "enable" => Some(true),
        "0" | "false" | "no" | "off" | "disable" => Some(false),
        _ => None,
    }
}

/// `true`, `30`, `init`, `every 30`.
fn sync(text: &str) -> Option<Sync> {
    let minutes = |text: &str, least: u64| {
        let minutes: u64 = text.parse().ok()?;
        let is_fine = (least..=24 * 60).contains(&minutes);
        is_fine.then(|| Duration::from_secs(minutes * 60))
    };
    // A bare 1 is `true` and a bare 0 `false`.
    if let Some(is_wanted) = yes_or_no(text) {
        return Some(if is_wanted {
            Sync::DEFAULT
        } else {
            Sync::Never
        });
    }
    if let Some(time) = minutes(text, 2) {
        return Some(Sync::Expire(time));
    }
    let mut words = text.split_whitespace();
    let word = words.next()?;
    let time = match words.next() {
        Some(time) => minutes(time, 1)?,
        None => Duration::from_secs(60 * 60),
    };
    match (word, words.next()) {
        ("init", None) => Some(Sync::Once),
        ("expire", None) => Some(Sync::Expire(time)),
        ("every", None) => Some(Sync::Every(time)),
        _ => None,
    }
}

/// The one of `names` that looks most like `word`, if one looks alike. A letter
/// too much, too few or wrong is one slip, and so are two in the wrong order;
/// how many there may be depends on the length.
fn nearest(word: &str, names: impl IntoIterator<Item = &'static str>) -> Option<&'static str> {
    let word: Vec<char> = word.to_lowercase().chars().take(41).collect();
    let most = match word.len() {
        0..=2 | 41.. => return None,
        3..=4 => 1,
        5..=8 => 2,
        _ => 3,
    };
    names
        .into_iter()
        .map(|name| (slips(&word, name), name))
        .filter(|(slips, _)| *slips <= most)
        .min_by_key(|(slips, _)| *slips)
        .map(|(_, name)| name)
}

fn slips(word: &[char], name: &str) -> usize {
    let name: Vec<char> = name.chars().collect();
    // The rows for the last two letters of `word`, and the one that is made.
    let mut before_last: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=name.len()).collect();
    for (i, letter) in word.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, other) in name.iter().enumerate() {
            let replaced = last[j] + usize::from(letter != other);
            let mut best = replaced.min(last[j + 1] + 1).min(row[j] + 1);
            if i > 0 && j > 0 && word[i - 1] == *other && name[j - 1] == *letter {
                best = best.min(before_last[j - 1] + 1);
            }
            row.push(best);
        }
        before_last = std::mem::replace(&mut last, row);
    }
    last.last().copied().unwrap_or(usize::MAX)
}

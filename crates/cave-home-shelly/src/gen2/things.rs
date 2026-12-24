// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.12.3 homeassistant/components/shelly/{sensor,binary_sensor,switch,light,cover,climate,event,fan,button,number,select,text,update,entity,utils}.py
//! What a device of the second generation or later has, as things of the home:
//! which entities, with which unique ids, names, classes and units.
//!
//! Home Assistant hides some of them until somebody asks for them. The home has
//! no such thing yet, so voltage, current and the energy of each phase are
//! there, and what is only about the device itself (its own temperature, how
//! well it receives the network, how long it has been on) is left out.

use super::known::{Effect, Known};
use super::target::{Kind, Target, VALVE, WALL};
use crate::models;
use crate::thing::{
    self, Blind, Measure, PLATFORM, Reading, Shine, Thing, Warmth, attributes, measure, own_name,
    with_colons,
};
use crate::value::{at, byte, is_yes, number, text, whole};
use crate::words::{self, Language, Words};
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::{Value, json};

/// What a device calls its sensor for water.
pub const LEAK: &str = "flood";

/// The presses a button of such a device tells (`RPC_INPUTS_EVENTS_TYPES`).
pub const PRESSES: [&str; 6] = [
    "btn_down",
    "btn_up",
    "single_push",
    "double_push",
    "triple_push",
    "long_push",
];

/// The whites of a light that does not say which it has.
const WHITES: (u32, u32) = (2700, 6500);

/// The components that are lights and shine in one colour (`All_LIGHT_TYPES`),
/// with the name of their method and what they are called.
const LIGHTS: [(&str, &str, Words); 5] = [
    ("light", "Light.Set", words::LIGHT),
    ("cct", "CCT.Set", words::WHITE_LIGHT),
    ("rgb", "RGB.Set", words::COLOR_LIGHT),
    ("rgbw", "RGBW.Set", words::COLOR_LIGHT),
    ("rgbcct", "RGBCCT.Set", words::COLOR_LIGHT),
];

/// What a component measures: the end of the unique id, where it is in the
/// status, and what it is.
type Row = (&'static str, &'static [&'static str], Measure);

const RETURNED: Measure = measure::ENERGY.called(words::ENERGY_RETURNED);

/// Of everything that switches power. The end of the unique id has the kind of
/// the component behind it, but for a relay, a blind and a fan.
const POWER: [Row; 5] = [
    ("power", &["apower"], measure::POWER),
    ENERGY,
    ("voltage", &["voltage"], measure::VOLTAGE),
    ("current", &["current"], measure::CURRENT),
    ("ret_energy", &["ret_aenergy", "total"], RETURNED),
];
const ENERGY: Row = ("energy", &["aenergy", "total"], measure::ENERGY);

/// Of a relay and a blind.
const FACTOR: Row = ("switch_pf", &["pf"], measure::POWER_FACTOR);

/// Of one phase, and of a meter for one phase.
const METER: [Row; 5] = [
    ("power_em1", &["act_power"], measure::POWER),
    ("aprt_power_em1", &["aprt_power"], measure::APPARENT_POWER),
    ("pf_em1", &["pf"], measure::POWER_FACTOR),
    ("voltage_em1", &["voltage"], measure::VOLTAGE),
    ("current_em1", &["current"], measure::CURRENT),
];
const METER_DATA: [Row; 2] = [
    ("total_act_energy", &["total_act_energy"], measure::ENERGY),
    ("total_act_ret_energy", &["total_act_ret_energy"], RETURNED),
];

/// Of a meter for three phases, all of them together.
const TOTALS: [Row; 4] = [
    ("total_act_power", &["total_act_power"], measure::POWER),
    (
        "total_aprt_power",
        &["total_aprt_power"],
        measure::APPARENT_POWER,
    ),
    ("total_current", &["total_current"], measure::CURRENT),
    (
        "n_current",
        &["n_current"],
        measure::CURRENT.called(words::NEUTRAL_CURRENT),
    ),
];
const TOTALS_DATA: [Row; 2] = [
    ("total_act", &["total_act"], measure::ENERGY),
    ("total_act_ret", &["total_act_ret"], RETURNED),
];

/// Of each phase, behind its letter.
const PHASE: [(&str, Measure); 5] = [
    ("act_power", measure::POWER),
    ("aprt_power", measure::APPARENT_POWER),
    ("pf", measure::POWER_FACTOR),
    ("voltage", measure::VOLTAGE),
    ("current", measure::CURRENT),
];
const PHASE_DATA: [(&str, Measure); 2] = [
    ("total_act_energy", measure::ENERGY),
    ("total_act_ret_energy", RETURNED),
];

/// Of components that measure one thing: their kind, and that.
const SENSORS: [(&str, Row); 6] = [
    (
        "temperature",
        ("temperature_tc", &["tC"], measure::TEMPERATURE),
    ),
    ("humidity", ("humidity_rh", &["rh"], measure::HUMIDITY)),
    (
        "illuminance",
        ("illuminance", &["lux"], measure::ILLUMINANCE),
    ),
    (
        "devicepower",
        ("battery", &["battery", "percent"], measure::BATTERY),
    ),
    ("voltmeter", ("voltmeter", &["voltage"], measure::VOLTAGE)),
    (
        "presencezone",
        ("presencezone_num_objects", &["num_objects"], OBJECTS),
    ),
];

const OBJECTS: Measure = Measure::plain(words::OBJECTS, Some("objects"));

/// What a device says of a sensor that it has not got. It gives it a value all the
/// same, such as -275 °C (`DRIVER_MISSING_ERROR`).
const IS_NOT_BUILT_IN: &str = "Sensor driver missing from firmware";

/// What a value is that a maker of a device has made, by its role.
const ROLES: [(&str, &str, Measure); 5] = [
    (
        "current_humidity",
        "number_current_humidity",
        measure::HUMIDITY,
    ),
    (
        "current_temperature",
        "number_current_temperature",
        measure::TEMPERATURE,
    ),
    (
        "flow_rate",
        "number_flow_rate",
        Measure::now(words::WATER_FLOW, "volume_flow_rate", "m³/min"),
    ),
    (
        "water_pressure",
        "number_water_pressure",
        Measure::now(words::WATER_PRESSURE, "pressure", "kPa"),
    ),
    (
        "water_temperature",
        "number_water_temperature",
        measure::TEMPERATURE.called(words::WATER_TEMPERATURE),
    ),
];

/// How damp and how light it is where a fan is, in its own words.
const LEVELS: [(&str, &str, Words, &[&str]); 2] = [
    (
        "hum",
        "fan_hum",
        words::HUMIDITY_LEVEL,
        &["low", "medium", "high", "very_high"],
    ),
    (
        "light",
        "fan_light",
        words::BRIGHTNESS,
        &["dark", "twilight", "bright"],
    ),
];

/// How a fan runs: by what it measures, or as somebody has set it.
pub const BY_ITSELF: &str = "auto";
pub const BY_HAND: &str = "manual";

/// The sensor for water that notices whether its cable is plugged in. Home
/// Assistant goes by the model as well.
const WITH_CABLE: &str = "S4SN-0071A";

/// What can be wrong with something that switches power.
const TROUBLES: [(&str, Words); 4] = [
    ("overtemp", words::OVERHEATING),
    ("overpower", words::OVERPOWERING),
    ("overvoltage", words::OVERVOLTAGE),
    ("overcurrent", words::OVERCURRENT),
];

/// Everything `known` has, as things of the home. `address` is where a browser
/// finds it.
pub fn things(known: &Known, address: Option<&str>, language: Language) -> Vec<Thing> {
    let mut view = View {
        known,
        address,
        language,
        things: Vec::new(),
    };
    view.update();
    view.relays();
    view.breakers();
    view.lights();
    view.strips();
    view.fans();
    view.covers();
    view.meters();
    view.sensors();
    view.alarms();
    view.inputs();
    view.codes();
    view.values();
    view.thermostats();
    view.valves();
    view.things
}

struct View<'a> {
    known: &'a Known,
    address: Option<&'a str>,
    language: Language,
    things: Vec<Thing>,
}

/// Where a thing belongs: to which device, and what goes before its name.
#[derive(Clone)]
struct Place {
    device: DeviceInfo,
    name: String,
}

impl View<'_> {
    fn mac(&self) -> &str {
        &self.known.info.mac
    }

    const fn word(&self, words: Words) -> &'static str {
        self.language.of(words)
    }

    /// The device itself.
    fn whole(&self) -> Place {
        let info = &self.known.info;
        let name = self.known.name().to_owned();
        let model = info
            .product
            .as_deref()
            .or_else(|| models::name(&info.model));
        Place {
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), info.mac.clone())],
                connections: vec![("mac".to_owned(), with_colons(&info.mac))],
                manufacturer: info.maker.clone().or_else(|| Some("Shelly".to_owned())),
                model: model.or(Some(&info.model)).map(str::to_owned),
                name: Some(name.clone()),
                sw_version: Some(info.version.clone()),
                hw_version: Some(format!("gen{}", info.generation)),
                configuration_url: self.address.map(|address| format!("http://{address}")),
                ..DeviceInfo::default()
            },
            name,
        }
    }

    /// The part `id` of the device, which is called `name`.
    fn part(&self, id: &str, name: String) -> Place {
        let whole = self.whole().device;
        Place {
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), format!("{}-{id}", self.mac()))],
                connections: Vec::new(),
                name: Some(name.clone()),
                via_device: whole.identifiers.into_iter().next(),
                sw_version: None,
                hw_version: None,
                ..whole
            },
            name,
        }
    }

    /// Where the channel `key` belongs. A device with several of them has a
    /// part for each; one with a single channel is that channel.
    fn channel(&self, key: &str, id: u64, word: Words, count: usize) -> Place {
        let own = own_name(self.known.settings(key));
        let whole = self.whole();
        if count < 2 {
            let name =
                own.map_or_else(|| whole.name.clone(), |own| format!("{} {own}", whole.name));
            return Place { name, ..whole };
        }
        let name = own.map_or_else(
            || format!("{} {} {id}", whole.name, self.word(word)),
            str::to_owned,
        );
        self.part(key, name)
    }

    fn add(
        &mut self,
        domain: &'static str,
        place: &Place,
        name: String,
        unique_id: &str,
        (reading, attributes): (Reading, Attributes),
    ) -> Option<&mut Thing> {
        self.things.push(Thing {
            domain,
            unique_id: format!("{}-{unique_id}", self.known.info.mac),
            name,
            device: place.device.clone(),
            reading,
            attributes,
            target: None,
        });
        self.things.last_mut()
    }

    /// Add a sensor if the device says something about it at all.
    fn measured(&mut self, place: &Place, key: &str, suffix: &str, row: Row) {
        let (id, path, measure) = row;
        let status = &self.known.status[key];
        // `null` is a sensor that does not know it at the moment.
        let is_there = path.first().is_some_and(|name| status.get(name).is_some());
        let errors = status["errors"].as_array().into_iter().flatten();
        let is_built_in = !errors.into_iter().any(|error| error == IS_NOT_BUILT_IN);
        if !is_there || !is_built_in {
            return;
        }
        let shown = (measure.state(at(status, path)), measure.attributes());
        let name = format!("{} {}", place.name, self.word(measure.name));
        self.add(
            thing::SENSOR,
            place,
            name,
            &format!("{key}-{id}{suffix}"),
            shown,
        );
    }

    /// Add something that is so or is not.
    fn is_so(
        &mut self,
        place: &Place,
        word: Words,
        unique_id: &str,
        class: Option<&str>,
        is_on: Option<bool>,
    ) {
        let shown = class.map_or_else(Attributes::new, |class| {
            attributes(json!({"device_class": class}))
        });
        let name = format!("{} {}", place.name, self.word(word));
        let shown = (Reading::on_off(is_on), shown);
        self.add(thing::BINARY_SENSOR, place, name, unique_id, shown);
    }

    fn update(&mut self) {
        let updates = &self.known.status["sys"]["available_updates"];
        if !updates.is_object() {
            return;
        }
        let latest = text(updates, &["stable", "version"]);
        let installed = Some(self.known.info.version.as_str()).filter(|text| !text.is_empty());
        let shown = thing::update(installed, latest);
        let place = self.whole();
        let name = format!("{} {}", place.name, self.word(words::FIRMWARE));
        self.add(thing::UPDATE, &place, name, "sys-fwupdate", shown);
    }

    /// What it uses.
    fn powers(&mut self, place: &Place, key: &str, suffix: &str) {
        for row in POWER {
            self.measured(place, key, suffix, row);
        }
    }

    /// Something that is one of `options`.
    fn chosen(
        &mut self,
        place: &Place,
        word: Words,
        unique_id: &str,
        options: &[&str],
        chosen: Option<&str>,
    ) {
        let name = format!("{} {}", place.name, self.word(word));
        let shown = attributes(json!({"device_class": "enum", "options": options}));
        let shown = (Reading::of(chosen.map(str::to_owned)), shown);
        self.add(thing::SENSOR, place, name, unique_id, shown);
    }

    /// What can be wrong with it.
    fn troubles(&mut self, place: &Place, key: &str) {
        let status = &self.known.status[key];
        if at(status, &["apower"]).is_none() {
            return;
        }
        let errors = at(status, &["errors"]).and_then(Value::as_array);
        for (trouble, word) in TROUBLES {
            let is_so = errors.is_some_and(|errors| errors.iter().any(|error| error == trouble));
            self.is_so(
                place,
                word,
                &format!("{key}-{trouble}"),
                Some("problem"),
                Some(is_so),
            );
        }
    }

    fn relays(&mut self) {
        let known = self.known;
        let relays: Vec<(u64, &str)> = known.parts("switch").collect();
        for (id, key) in &relays {
            let place = self.channel(key, *id, words::OUTPUT, relays.len());
            let is_on = at(&known.status, &[key, "output"]).and_then(Value::as_bool);
            let reading = Reading::on_off(is_on);
            if !known.is_relay_of_thermostat() {
                let (domain, shown) = if known.is_lamp(*id) {
                    let shine = Shine {
                        is_on: is_on == Some(true),
                        modes: vec!["onoff"],
                        mode: "onoff",
                        ..Shine::default()
                    };
                    (thing::LIGHT, shine.attributes())
                } else {
                    (thing::SWITCH, Attributes::new())
                };
                let name = place.name.clone();
                if let Some(relay) = self.add(domain, &place, name, key, (reading, shown)) {
                    relay.target = Some(target(key, *id, Kind::Relay));
                }
            }
            self.powers(&place, key, "");
            self.measured(&place, key, "", FACTOR);
            self.troubles(&place, key);
        }
    }

    /// Circuit breakers. One whose safety switch is on takes no command.
    fn breakers(&mut self) {
        let known = self.known;
        let breakers: Vec<(u64, &str)> = known.parts("cb").collect();
        for (id, key) in &breakers {
            let place = self.channel(key, *id, words::BREAKER, breakers.len());
            let said = |name: &str| at(&known.status, &[key, name]).and_then(Value::as_bool);
            let (is_on, is_safe) = (said("output"), said("safety"));
            let reading = if is_safe == Some(true) {
                Reading::Away
            } else {
                Reading::on_off(is_on)
            };
            let (name, unique_id) = (place.name.clone(), format!("{key}-cb"));
            let shown = (reading, Attributes::new());
            if let Some(breaker) = self.add(thing::SWITCH, &place, name, &unique_id, shown) {
                breaker.target = Some(target(key, *id, Kind::Breaker));
            }
            let unique_id = format!("{key}-cb_output");
            self.is_so(&place, words::OUTPUT, &unique_id, Some("power"), is_on);
            // On is open there, and open is not safe.
            let is_open = is_safe.map(|is_safe| !is_safe);
            let (word, unique_id) = (words::SAFETY_SWITCH, format!("{key}-cb_safety"));
            self.is_so(&place, word, &unique_id, Some("lock"), is_open);
        }
    }

    fn lights(&mut self) {
        let known = self.known;
        let count = LIGHTS
            .iter()
            .map(|(kind, ..)| known.parts(kind).count())
            .sum();
        for (kind, method, word) in LIGHTS {
            for (id, key) in known.parts(kind) {
                let place = self.channel(key, id, word, count);
                let status = &known.status[key];
                let shine = shine(kind, status, known.settings(key));
                let is_on = at(status, &["output"]).and_then(Value::as_bool);
                let shown = (Reading::on_off(is_on), shine.attributes());
                let name = place.name.clone();
                if let Some(light) = self.add(thing::LIGHT, &place, name, key, shown) {
                    let has_modes = at(status, &["mode"]).is_some();
                    light.target = Some(target(key, id, Kind::Light { method, has_modes }));
                }
                let suffix = format!("_{kind}");
                if kind == "rgbcct" {
                    // Of a bulb, Home Assistant shows no more.
                    let [power, energy, ..] = POWER;
                    self.measured(&place, key, &suffix, power);
                    self.measured(&place, key, &suffix, energy);
                } else {
                    self.powers(&place, key, &suffix);
                }
            }
        }
    }

    /// Lights of many small ones, which can show something by themselves.
    fn strips(&mut self) {
        let known = self.known;
        let strips: Vec<(u64, &str)> = known.parts("ledstrip").collect();
        for (id, key) in &strips {
            let place = self.channel(key, *id, words::LIGHT, strips.len());
            let status = &known.status[*key];
            let effect = text(status, &["effect"]);
            let is_now = |one: &&Effect| Some(one.name.as_str()) == effect;
            // The colour somebody has chosen is not the one it shines in if
            // the effect has its own.
            let has_color = known
                .effects
                .iter()
                .find(is_now)
                .is_some_and(|one| one.has_color);
            let is_on = is_yes(status, &["on"]);
            let names = known.effects.iter().map(|one| one.name.clone());
            let shine = Shine {
                is_on,
                modes: vec!["rgb"],
                mode: "rgb",
                features: thing::EFFECT,
                brightness: number(status, &["brightness"]).map(thing::from_percent),
                rgb: thing::three(status, &["rgb"]).filter(|_| has_color),
                effects: Some(names.collect()),
                effect: effect.map(str::to_owned),
                ..Shine::default()
            };
            let shown = (Reading::on_off(Some(is_on)), shine.attributes());
            let name = place.name.clone();
            if let Some(light) = self.add(thing::LIGHT, &place, name, key, shown) {
                let kind = Kind::Strip {
                    effects: known.effects.clone(),
                    has_color,
                };
                light.target = Some(target(key, *id, kind));
            }
        }
    }

    fn fans(&mut self) {
        let known = self.known;
        let fans: Vec<(u64, &str)> = known.parts("fan").collect();
        for (id, key) in &fans {
            let place = self.channel(key, *id, words::FAN, fans.len());
            let status = &known.status[*key];
            let is_on = at(status, &["on"]).and_then(Value::as_bool);
            // It says how fast it was when it is off.
            let speed = number(status, &["speed"]).map(whole);
            let speed = speed.filter(|_| is_on == Some(true));
            let mode = text(status, &["mode"]);
            let shown = attributes(json!({
                "supported_features": thing::FAN_ALL,
                "percentage": speed.unwrap_or(0),
                "percentage_step": 1.0,
                "preset_modes": [BY_ITSELF, BY_HAND],
                "preset_mode": mode,
            }));
            let (name, shown) = (place.name.clone(), (Reading::on_off(is_on), shown));
            if let Some(fan) = self.add(thing::FAN, &place, name, key, shown) {
                fan.target = Some(target(key, *id, Kind::Fan { speed }));
            }
            if let Some(is_fastest) = at(status, &["boost", "active"]).and_then(Value::as_bool) {
                let name = format!("{} {}", place.name, self.word(words::BOOST));
                // It does so only while it runs by itself.
                let reading = if mode == Some(BY_ITSELF) {
                    Reading::on_off(Some(is_fastest))
                } else {
                    Reading::Away
                };
                let unique_id = format!("{key}-fan_boost");
                let shown = (reading, Attributes::new());
                if let Some(boost) = self.add(thing::SWITCH, &place, name, &unique_id, shown) {
                    boost.target = Some(target(key, *id, Kind::Boost));
                }
            }
            for (field, unique_id, word, options) in LEVELS {
                if let Some(level) = at(status, &[field]) {
                    let level = text(level, &["level"]);
                    self.chosen(&place, word, &format!("{key}-{unique_id}"), options, level);
                }
            }
            self.measured(&place, key, "", ENERGY);
        }
    }

    fn covers(&mut self) {
        let known = self.known;
        let covers: Vec<(u64, &str)> = known.parts("cover").collect();
        for (id, key) in &covers {
            let place = self.channel(key, *id, words::COVER, covers.len());
            let status = &known.status[*key];
            let has_position = is_yes(status, &["pos_control"]);
            let has_slats = is_yes(known.settings(key), &["slat", "enable"]);
            let place_of = |name: &str| at(status, &[name]).and_then(Value::as_i64);
            let state = match text(status, &["state"]) {
                Some("opening") => "opening",
                Some("closing") => "closing",
                // Some call it `stopped` at the bottom as well.
                Some(_) if has_position && place_of("current_pos") == Some(0) => "closed",
                Some(_) if has_position => "open",
                Some("closed") => "closed",
                // One that has never measured its way knows where it went last,
                // and before that nothing at all.
                Some("stopped") => match text(status, &["last_direction"]) {
                    Some("close") => "closed",
                    Some(_) => "open",
                    None => thing::UNKNOWN,
                },
                Some(_) => "open",
                None => thing::UNKNOWN,
            };
            let mut features = thing::COVER_BASE;
            if has_position {
                features |= thing::COVER_POSITION;
            }
            if has_slats {
                features |= thing::COVER_TILT;
            }
            let blind = Blind {
                state,
                features,
                position: place_of("current_pos").filter(|_| has_position),
                tilt: place_of("slat_pos"),
                is_assumed: !has_position,
            };
            let shown = (Reading::Is(state.to_owned()), blind.attributes());
            let name = place.name.clone();
            if let Some(cover) = self.add(thing::COVER, &place, name, key, shown) {
                let kind = Kind::Cover {
                    has_position,
                    has_slats,
                };
                cover.target = Some(target(key, *id, kind));
            }
            self.powers(&place, key, "");
            self.measured(&place, key, "", FACTOR);
            self.troubles(&place, key);
        }
    }

    fn meters(&mut self) {
        let known = self.known;
        for (id, key) in known.parts("pm1") {
            let place = self.channel(key, id, words::ENERGY_METER, 1);
            self.powers(&place, key, "_pm1");
        }
        let singles: Vec<(u64, &str)> = known.parts("em1").collect();
        for (id, key) in &singles {
            let place = self.channel(key, *id, words::ENERGY_METER, singles.len());
            for row in METER {
                self.measured(&place, key, "", row);
            }
            for row in METER_DATA {
                self.measured(&place, &format!("em1data:{id}"), "", row);
            }
        }
        for (id, key) in known.parts("em") {
            let whole = self.whole();
            let data = format!("emdata:{id}");
            for row in TOTALS {
                // Not every device has somebody to measure it.
                let is_measured =
                    row.0 != "n_current" || at(&known.status, &[key, "n_current"]).is_some();
                if is_measured {
                    self.measured(&whole, key, "", row);
                }
            }
            for row in TOTALS_DATA {
                self.measured(&whole, &data, "", row);
            }
            for phase in ["a", "b", "c"] {
                let letter = phase.to_uppercase();
                let name = format!("{} {} {letter}", whole.name, self.word(words::PHASE));
                let place = self.part(&format!("{key}-{phase}"), name);
                for (key, rows) in [(key, &PHASE[..]), (data.as_str(), &PHASE_DATA[..])] {
                    for (what, measure) in rows {
                        self.phase(&place, key, &format!("{phase}_{what}"), measure);
                    }
                }
            }
        }
    }

    fn phase(&mut self, place: &Place, key: &str, field: &str, measure: &Measure) {
        let Some(value) = self.known.status[key].get(field) else {
            return;
        };
        let shown = (measure.state(Some(value)), measure.attributes());
        let name = format!("{} {}", place.name, self.word(measure.name));
        self.add(thing::SENSOR, place, name, &format!("{key}-{field}"), shown);
    }

    /// Where one of several sensors of a kind belongs, called by its own name
    /// or by its number.
    fn one_of(&self, key: &str, kind: &str) -> (Place, String) {
        let place = self.whole();
        let place_in_line = self.known.parts(kind).position(|(_, other)| other == key);
        let count = self.known.parts(kind).count();
        if let Some(own) = own_name(self.known.settings(key)) {
            let name = format!("{} {own}", place.name);
            return (Place { name, ..place }, String::new());
        }
        let number = place_in_line.filter(|_| count > 1);
        let number = number.map_or_else(String::new, |line| format!(" {}", line + 1));
        (place, number)
    }

    fn sensors(&mut self) {
        let known = self.known;
        for (kind, row) in SENSORS {
            for (_, key) in known.parts(kind) {
                // A place it does not look at.
                if known.settings(key)["enable"] == json!(false) {
                    continue;
                }
                let is_mains = kind == "devicepower"
                    && at(&known.status, &[key, "battery", "percent"]).is_none();
                let (place, number) = self.one_of(key, kind);
                let before = self.things.len();
                if !is_mains {
                    self.measured(&place, key, "", row);
                }
                if let Some(sensor) = self.things.get_mut(before) {
                    sensor.name.push_str(&number);
                }
            }
        }
        for (_, key) in known.parts("devicepower") {
            if let Some(external) = at(&known.status, &[key, "external"]) {
                let is_there = is_yes(external, &["present"]);
                let unique_id = format!("{key}-external_power");
                let (place, word) = (self.whole(), words::EXTERNAL_POWER);
                self.is_so(&place, word, &unique_id, Some("power"), Some(is_there));
            }
        }
        for (_, key) in known.parts("illuminance") {
            if let Some(level) = text(&known.status, &[key, "illumination"]) {
                let options = ["dark", "twilight", "bright"];
                let unique_id = format!("{key}-illuminance_illumination");
                let (place, word) = (self.whole(), words::BRIGHTNESS);
                self.chosen(&place, word, &unique_id, &options, Some(level));
            }
        }
        for (_, key) in known.parts("voltmeter") {
            let unit = text(known.settings(key), &["xvoltage", "unit"]);
            let measure = Measure::plain(words::VOLTMETER_VALUE, None);
            self.converted(key, "xvoltage", "voltmeter_value", measure, unit);
        }
    }

    /// A value the household has the device work out, in a unit of its own.
    fn converted(
        &mut self,
        key: &str,
        field: &str,
        id: &str,
        measure: Measure,
        unit: Option<&str>,
    ) {
        let path = field.split('.').collect::<Vec<_>>();
        let status = &self.known.status[key];
        let Some(value) = at(status, &path) else {
            return;
        };
        let mut shown = measure.attributes();
        if let Some(unit) = unit {
            shown.insert("unit_of_measurement".to_owned(), json!(unit));
        }
        let kind = key.split_once(':').map_or(key, |(kind, _)| kind);
        let (place, number) = self.one_of(key, kind);
        let name = format!("{} {}{number}", place.name, self.word(measure.name));
        let shown = (measure.state(Some(value)), shown);
        self.add(thing::SENSOR, &place, name, &format!("{key}-{id}"), shown);
    }

    fn alarms(&mut self) {
        let known = self.known;
        for (kind, word, class) in [
            ("smoke", words::SMOKE, "smoke"),
            (LEAK, words::LEAK, "moisture"),
        ] {
            for (_, key) in known.parts(kind) {
                let status = &known.status[key];
                let (place, _) = self.one_of(key, kind);
                let is_on = at(status, &["alarm"]).and_then(Value::as_bool);
                self.is_so(&place, word, &format!("{key}-{kind}"), Some(class), is_on);
                if kind == LEAK && known.info.model == WITH_CABLE && is_on.is_some() {
                    let errors = at(status, &["errors"]).and_then(Value::as_array);
                    let is_loose = errors.is_some_and(|errors| {
                        errors.iter().any(|error| error == "cable_unplugged")
                    });
                    let unique_id = format!("{key}-{LEAK}_cable_unplugged");
                    let (word, class) = (words::CABLE, Some("problem"));
                    self.is_so(&place, word, &unique_id, class, Some(is_loose));
                }
                if kind == LEAK && status.get("mute").is_some() {
                    let is_mute = is_yes(status, &["mute"]);
                    self.is_so(
                        &place,
                        words::MUTE,
                        &format!("{key}-mute"),
                        None,
                        Some(is_mute),
                    );
                }
            }
        }
        self.movements();
        for (_, key) in known.parts("occupancy") {
            let (place, _) = self.one_of(key, "occupancy");
            let is_there = at(&known.status, &[key, "value"]).and_then(Value::as_bool);
            let (word, unique_id) = (words::OCCUPANCY, format!("{key}-occupancy"));
            self.is_so(&place, word, &unique_id, Some("occupancy"), is_there);
        }
        let presence = &known.status["presence"];
        if presence.get("num_objects").is_some()
            && known.settings("presence")["enable"] != json!(false)
        {
            let place = self.whole();
            let count = number(presence, &["num_objects"]);
            let is_there = count.map(|count| count > 0.0);
            let row = ("presence_num_objects", &["num_objects"][..], OBJECTS);
            self.measured(&place, "presence", "", row);
            let unique_id = "presence-presence_num_objects";
            self.is_so(
                &place,
                words::OCCUPANCY,
                unique_id,
                Some("occupancy"),
                is_there,
            );
        }
        for (_, key) in known.parts("presencezone") {
            if known.settings(key)["enable"] != json!(false) {
                let (place, _) = self.one_of(key, "presencezone");
                let is_there = at(&known.status, &[key, "value"]).and_then(Value::as_bool);
                let unique_id = format!("{key}-presencezone_state");
                self.is_so(
                    &place,
                    words::OCCUPANCY,
                    &unique_id,
                    Some("occupancy"),
                    is_there,
                );
            }
        }
    }

    /// What a sensor or a camera notices, in all it sees and in a part of it.
    fn movements(&mut self) {
        let known = self.known;
        for (kind, end) in [
            ("motion", "motion"),
            ("camera", "camera_motion"),
            ("camerazone", "camerazone_motion"),
        ] {
            for (id, key) in known.parts(kind) {
                if known.settings(key)["enable"] == json!(false) {
                    continue;
                }
                let Some(motion) = at(&known.status, &[key, "motion"]) else {
                    continue;
                };
                let (mut place, _) = self.one_of(key, kind);
                if kind == "camerazone" && own_name(known.settings(key)).is_none() {
                    place.name = format!("{} {} {id}", place.name, self.word(words::ZONE));
                }
                let (word, unique_id) = (words::MOTION, format!("{key}-{end}"));
                self.is_so(&place, word, &unique_id, Some("motion"), motion.as_bool());
            }
        }
    }

    /// The buttons of the remote controls a device has learned. They belong to
    /// what each of them is for: a television, say.
    fn codes(&mut self) {
        let known = self.known;
        for (id, key) in known.parts("ircode") {
            let settings = known.settings(key);
            let of = at(settings, &["device_id"]).and_then(Value::as_u64);
            let place = of.map_or_else(
                || self.whole(),
                |of| {
                    let part = format!("irdevice:{of}");
                    let name = own_name(known.settings(&part)).map_or_else(
                        || format!("{} {of}", self.word(words::REMOTE_DEVICE)),
                        str::to_owned,
                    );
                    self.part(&part, name)
                },
            );
            let name = own_name(settings).map_or_else(
                || format!("{} {id}", self.word(words::REMOTE_BUTTON)),
                str::to_owned,
            );
            let name = format!("{} {name}", place.name);
            // The number is given again, and this is not.
            let own = text(&known.status, &[key, "uid"]);
            let own = own.map_or_else(String::new, |own| format!("-{own}"));
            let unique_id = format!("{key}-ircode{own}");
            let shown = (Reading::of(None), Attributes::new());
            if let Some(button) = self.add(thing::BUTTON, &place, name, &unique_id, shown) {
                button.target = Some(target(key, id, Kind::Code));
            }
        }
    }

    /// The switches and buttons on the wall, and what else is connected there.
    fn inputs(&mut self) {
        let known = self.known;
        let count = known.parts("input").count();
        for (id, key) in known.parts("input") {
            let settings = known.settings(key);
            if settings["enable"] == json!(false) {
                continue;
            }
            let place = self.whole();
            let word = self.word(words::INPUT);
            let own = own_name(settings).map(str::to_owned);
            match text(settings, &["type"]) {
                Some("button") => {
                    let own = own.unwrap_or_else(|| {
                        if count > 1 {
                            format!("{word} {id}")
                        } else {
                            word.to_owned()
                        }
                    });
                    let shown = json!({"device_class": "button", "event_types": PRESSES});
                    let shown = (Reading::Pressed, attributes(shown));
                    let name = format!("{} {own}", place.name);
                    self.add(thing::EVENT, &place, name, key, shown);
                }
                Some("switch") => {
                    let own = own.unwrap_or_else(|| format!("{word} {id}"));
                    // `null` is one that does not know it, and one without a
                    // state is not there.
                    let Some(state) = known.status[key].get("state") else {
                        continue;
                    };
                    let is_on = state.as_bool();
                    let shown = attributes(json!({"device_class": "power"}));
                    let shown = (Reading::on_off(is_on), shown);
                    let name = format!("{} {own}", place.name);
                    let unique_id = format!("{key}-input");
                    self.add(thing::BINARY_SENSOR, &place, name, &unique_id, shown);
                }
                Some("analog") => {
                    let unit = text(settings, &["xpercent", "unit"]);
                    let [level, value] =
                        [words::LEVEL, words::LEVEL_VALUE].map(|word| Measure::plain(word, None));
                    self.converted(key, "percent", "analoginput", level, Some("%"));
                    self.converted(key, "xpercent", "analoginput_xpercent", value, unit);
                }
                Some("count") => {
                    let unit = |name: &str| text(settings, &[name, "unit"]);
                    let (total, frequency) = (unit("xcounts"), unit("xfreq"));
                    let plain = |word: Words| Measure::plain(word, None);
                    let count = plain(words::PULSE_COUNTER).counted(Some("total"));
                    let value = plain(words::PULSE_COUNTER_VALUE).counted(None);
                    let [often, worked_out] = [words::FREQUENCY, words::FREQUENCY_VALUE].map(plain);
                    for (field, id, measure, unit) in [
                        ("counts.total", "pulse_counter", count, Some("pulse")),
                        ("counts.xtotal", "counter_value", value, total),
                        ("freq", "counter_frequency", often, Some("Hz")),
                        ("xfreq", "counter_frequency_value", worked_out, frequency),
                    ] {
                        self.converted(key, field, id, measure, unit);
                    }
                }
                _ => {}
            }
        }
    }

    /// The values a household or a maker has made.
    fn values(&mut self) {
        let known = self.known;
        for (kind, word) in [
            ("boolean", words::SWITCH),
            ("button", words::BUTTON),
            ("number", words::NUMBER),
            ("enum", words::ENUM),
            ("text", words::TEXT),
        ] {
            for (id, key) in known.parts(kind) {
                let settings = known.settings(key);
                let value = at(&known.status, &[key, "value"]);
                let place = self.whole();
                let role = text(settings, &["role"]).unwrap_or("generic");
                // One that does not say how it wants to be shown is a button, or
                // not shown at all.
                let view = text(settings, &["meta", "ui", "view"]).unwrap_or("button");
                let is_button = view == "button";
                if role == "generic" && is_button != (kind == "button") {
                    continue;
                }
                if role != "generic" {
                    let row = ROLES
                        .iter()
                        .find(|(name, ..)| kind == "number" && *name == role);
                    if let Some((_, unique_id, measure)) = row {
                        self.measured(&place, key, "", (unique_id, &["value"], *measure));
                    }
                    continue;
                }
                let own = own_name(settings)
                    .map_or_else(|| format!("{} {id}", self.word(word)), str::to_owned);
                let name = format!("{} {own}", place.name);
                let (domain, shown) = made(kind, settings, value);
                let made = match domain {
                    thing::BUTTON => Some(Kind::Button),
                    thing::SWITCH => Some(Kind::Boolean),
                    thing::NUMBER => Some(Kind::Number {
                        least: number(settings, &["min"]).unwrap_or(f64::MIN),
                        most: number(settings, &["max"]).unwrap_or(f64::MAX),
                    }),
                    thing::SELECT => Some(Kind::Choice(options(settings))),
                    thing::TEXT => Some(Kind::Text),
                    _ => None,
                };
                let unique_id = format!("{key}-{kind}_generic");
                if let Some(added) = self.add(domain, &place, name, &unique_id, shown) {
                    added.target = made.map(|kind| target(key, id, kind));
                }
            }
        }
    }

    fn thermostats(&mut self) {
        let known = self.known;
        for (id, key) in known.parts("thermostat") {
            let status = &known.status[key];
            let is_cooling = text(known.settings(key), &["type"]) == Some("cooling");
            let (mode, busy) = if is_cooling {
                ("cool", "cooling")
            } else {
                ("heat", "heating")
            };
            let is_on = is_yes(status, &["enable"]);
            // Its relay can be the other way round.
            let is_busy =
                is_yes(status, &["output"]) != is_yes(known.settings(key), &["invert_output"]);
            let warmth = Warmth {
                modes: vec!["off", mode],
                range: (*WALL.start(), *WALL.end()),
                step: 0.5,
                features: thing::CLIMATE_TARGET | thing::CLIMATE_OFF | thing::CLIMATE_ON,
                now: number(status, &["current_C"]),
                target: number(status, &["target_C"]),
                humidity: number(&known.status[format!("humidity:{id}")], &["rh"]),
                action: if is_busy { busy } else { "idle" },
                presets: None,
            };
            let state = if is_on { mode } else { "off" };
            let place = self.whole();
            let shown = (Reading::Is(state.to_owned()), warmth.attributes());
            let name = format!("{} {}", place.name, self.word(words::THERMOSTAT));
            if let Some(climate) = self.add(thing::CLIMATE, &place, name, key, shown) {
                climate.target = Some(target(key, id, Kind::Thermostat { mode }));
            }
        }
    }

    /// The valves of radiators that a gateway speaks for.
    fn valves(&mut self) {
        let known = self.known;
        for (id, key) in known.parts("blutrv") {
            let settings = known.settings(key);
            let status = &known.status[key];
            let Some(address) = text(settings, &["addr"]) else {
                continue;
            };
            let name = own_name(settings).map_or_else(
                || format!("shellyblutrv-{}", address.replace(':', "")),
                str::to_owned,
            );
            let gateway = self.whole().device;
            let place = Place {
                device: DeviceInfo {
                    identifiers: vec![(PLATFORM.to_owned(), address.to_owned())],
                    connections: vec![(thing::BLUETOOTH.to_owned(), address.to_owned())],
                    manufacturer: Some("Shelly".to_owned()),
                    model: Some("Shelly BLU TRV".to_owned()),
                    name: Some(name.clone()),
                    sw_version: text(status, &["fw_ver"]).map(str::to_owned),
                    via_device: gateway.identifiers.into_iter().next(),
                    ..DeviceInfo::default()
                },
                name: name.clone(),
            };
            let is_enabled = settings["enable"] != json!(false);
            let is_open = number(status, &["pos"]).is_some_and(|position| position > 0.0);
            let warmth = Warmth {
                modes: vec!["heat"],
                range: (*VALVE.start(), *VALVE.end()),
                step: 0.1,
                features: thing::CLIMATE_TARGET | thing::CLIMATE_ON,
                now: number(status, &["current_C"]),
                target: number(status, &["target_C"]).filter(|_| is_enabled),
                humidity: None,
                action: if is_open { "heating" } else { "idle" },
                presets: None,
            };
            let shown = (Reading::Is("heat".to_owned()), warmth.attributes());
            if let Some(climate) = self.add(thing::CLIMATE, &place, name, key, shown) {
                // It is the valve and not the gateway that it is known by.
                climate.unique_id = format!("{address}-{key}");
                climate.target = Some(target(key, id, Kind::Valve));
            }
            self.measured(
                &place,
                key,
                "",
                ("blutrv_battery", &["battery"], measure::BATTERY),
            );
            let position = Measure::plain(words::VALVE_POSITION, Some("%"));
            self.measured(&place, key, "", ("valve_position", &["pos"], position));
            let errors = at(status, &["errors"]).and_then(Value::as_array);
            let is_raw = errors.is_some_and(|all| all.iter().any(|one| one == "not_calibrated"));
            let unique_id = format!("{key}-calibration");
            self.is_so(
                &place,
                words::CALIBRATION,
                &unique_id,
                Some("problem"),
                Some(is_raw),
            );
        }
    }
}

fn target(key: &str, id: u64, kind: Kind) -> thing::Target {
    thing::Target::Gen2(Target {
        key: key.to_owned(),
        id,
        kind,
    })
}

/// How the light `status` of the kind `kind` shines.
fn shine(kind: &str, status: &Value, settings: &Value) -> Shine {
    let (modes, mode) = match kind {
        "cct" => (vec!["color_temp"], "color_temp"),
        "rgb" => (vec!["rgb"], "rgb"),
        "rgbw" => (vec!["rgbw"], "rgbw"),
        "rgbcct" if text(status, &["mode"]) == Some("cct") => {
            (vec!["color_temp", "rgb"], "color_temp")
        }
        "rgbcct" => (vec!["color_temp", "rgb"], "rgb"),
        _ => (vec!["brightness"], "brightness"),
    };
    let limit = |place: usize| {
        let limit = at(settings, &["ct_range"])?.get(place)?.as_u64()?;
        u32::try_from(limit).ok()
    };
    let whites = limit(0).zip(limit(1)).unwrap_or(WHITES);
    Shine {
        is_on: is_yes(status, &["output"]),
        whites: modes.contains(&"color_temp").then_some(whites),
        modes,
        mode,
        features: thing::TRANSITION,
        brightness: number(status, &["brightness"]).map(thing::from_percent),
        kelvin: number(status, &["ct"]).and_then(|kelvin| u32::try_from(whole(kelvin)).ok()),
        rgb: thing::three(status, &["rgb"]),
        white: number(status, &["white"]).map(byte),
        effects: None,
        effect: None,
    }
}

/// A value of the kind `kind` that a household has made. What it is in the home
/// goes by how it is shown in the app (`VIRTUAL_COMPONENTS_MAP`).
fn made(
    kind: &str,
    settings: &Value,
    value: Option<&Value>,
) -> (&'static str, (Reading, Attributes)) {
    let ui = &settings["meta"]["ui"];
    let view = text(ui, &["view"]).unwrap_or("label");
    let unit = text(ui, &["unit"]).map(|unit| if unit == "m3/min" { "m³/min" } else { unit });
    let mut shown = Attributes::new();
    let mut has = |name: &str, value: Value| shown.insert(name.to_owned(), value);
    let plain = value.and_then(crate::value::plain);
    let (domain, reading) = match (kind, view) {
        ("boolean", "toggle") => (
            thing::SWITCH,
            Reading::on_off(value.and_then(Value::as_bool)),
        ),
        ("boolean", _) => {
            let reading = Reading::on_off(value.and_then(Value::as_bool));
            (thing::BINARY_SENSOR, reading)
        }
        // The device does not say when it was pressed last.
        ("button", _) => (thing::BUTTON, Reading::of(None)),
        ("number", "field" | "slider") => {
            has("min", settings["min"].clone());
            has("max", settings["max"].clone());
            has(
                "step",
                at(ui, &["step"]).cloned().unwrap_or_else(|| json!(1)),
            );
            has(
                "mode",
                json!(if view == "slider" { "slider" } else { "box" }),
            );
            (thing::NUMBER, Reading::of(plain))
        }
        ("enum", _) => {
            let options = options(settings);
            let titles: Vec<&String> = options.iter().map(|(title, _)| title).collect();
            has("options", json!(titles));
            let chosen = value.and_then(Value::as_str);
            let title = options
                .iter()
                .find(|(_, option)| Some(option.as_str()) == chosen);
            let reading = Reading::of(title.map(|(title, _)| title.clone()));
            if view == "dropdown" {
                (thing::SELECT, reading)
            } else {
                has("device_class", json!("enum"));
                (thing::SENSOR, reading)
            }
        }
        ("text", "field") => {
            has("min", json!(0));
            has("max", json!(255));
            has("mode", json!("text"));
            (thing::TEXT, Reading::of(plain))
        }
        _ => (thing::SENSOR, Reading::of(plain)),
    };
    if let Some(unit) = unit.filter(|_| kind == "number") {
        has("unit_of_measurement", json!(unit));
    }
    (domain, (reading, shown))
}

/// What there is to choose from: how it is called, and how the device calls it.
fn options(settings: &Value) -> Vec<(String, String)> {
    let titles = &settings["meta"]["ui"]["titles"];
    let options = settings["options"].as_array().into_iter().flatten();
    options
        .filter_map(Value::as_str)
        .map(|option| {
            let title = text(titles, &[option]).unwrap_or(option);
            (title.to_owned(), option.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen2::known::Info;
    use crate::thing::fields;

    /// Everything a device with these components has.
    fn all(components: &[(&str, Value, Value)]) -> Option<Vec<Thing>> {
        let info = Info::read(&json!({
            "id": "shellyone-00005e005301", "mac": "00005E005301", "model": "SNSW-X", "gen": 3,
            "ver": "1.4.4", "auth_en": false,
        }))?;
        let mut config = json!({"sys": {"device": {"name": "Attic"}}});
        let mut status = json!({"sys": {}});
        for (key, one, other) in components {
            config[*key] = one.clone();
            status[*key] = other.clone();
        }
        let known = Known::new(info, fields(config), fields(status));
        Some(things(&known, Some("192.0.2.10"), Language::English))
    }

    /// The same: the domain, the end of the unique id, the name and the state.
    fn told(components: &[(&str, Value, Value)]) -> Vec<String> {
        let things = all(components).into_iter().flatten();
        let mut told: Vec<String> = things
            .map(|thing| {
                let link = thing.device.configuration_url.as_deref();
                assert_eq!(link, Some("http://192.0.2.10"));
                let id = thing.unique_id.trim_start_matches("00005E005301-");
                let state = match thing.reading {
                    Reading::Is(state) => state,
                    other => format!("{other:?}"),
                };
                format!("{} {id} `{}` {state}", thing.domain, thing.name)
            })
            .collect();
        told.sort();
        told
    }

    #[test]
    fn a_meter_for_one_phase_is_the_device_or_a_part_of_it() {
        let status = json!({
            "act_power": 1.0, "aprt_power": 2.0, "pf": 0.5, "voltage": 230.0, "current": 0.1,
        });
        let data = json!({"total_act_energy": 1000.0, "total_act_ret_energy": 0.0});
        let one = ("em1:0", json!({"name": null}), status);
        let counts = ("em1data:0", json!({}), data);
        assert_eq!(
            told(&[one.clone(), counts]),
            [
                "sensor em1:0-aprt_power_em1 `Attic Apparent power` 2.0",
                "sensor em1:0-current_em1 `Attic Current` 0.1",
                "sensor em1:0-pf_em1 `Attic Power factor` 0.5",
                "sensor em1:0-power_em1 `Attic Power` 1.0",
                "sensor em1:0-voltage_em1 `Attic Voltage` 230.0",
                "sensor em1data:0-total_act_energy `Attic Energy` 1.0",
                "sensor em1data:0-total_act_ret_energy `Attic Energy returned` 0.0",
            ]
        );
        let power = json!({"act_power": 5.0});
        let two = [
            ("em1:0", json!({"name": "Oven"}), power.clone()),
            ("em1:1", json!({"name": null}), power),
        ];
        assert_eq!(
            told(&two),
            [
                "sensor em1:0-power_em1 `Oven Power` 5.0",
                "sensor em1:1-power_em1 `Attic Energy meter 1 Power` 5.0",
            ]
        );
        let clamp =
            json!({"apower": 3.0, "voltage": 231.0, "current": 0.2, "aenergy": {"total": 5}});
        assert_eq!(
            told(&[("pm1:0", json!({"name": null}), clamp)]),
            [
                "sensor pm1:0-current_pm1 `Attic Current` 0.2",
                "sensor pm1:0-energy_pm1 `Attic Energy` 0.005",
                "sensor pm1:0-power_pm1 `Attic Power` 3.0",
                "sensor pm1:0-voltage_pm1 `Attic Voltage` 231.0",
            ]
        );
    }

    #[test]
    fn a_wire_that_nobody_measures_is_left_out() {
        for (current, is_there) in [(json!(0.4), true), (json!(null), false)] {
            let status = json!({"total_act_power": 1.0, "n_current": current, "a_voltage": 230.0});
            let told = told(&[("em:0", json!({"name": null}), status)]);
            let wire = "sensor em:0-n_current `Attic Neutral current` 0.4".to_owned();
            assert_eq!(told.contains(&wire), is_there);
            let voltage = "sensor em:0-a_voltage `Attic Phase A Voltage` 230.0".to_owned();
            assert!(told.contains(&voltage), "{told:?}");
            assert_eq!(told.len(), 2 + usize::from(is_there));
        }
    }

    #[test]
    fn a_battery_is_one_and_the_mains_are_none() {
        let external = json!({"present": true});
        let mains = json!({"battery": {"V": null, "percent": null}, "external": external});
        assert_eq!(
            told(&[("devicepower:0", json!({}), mains)]),
            ["binary_sensor devicepower:0-external_power `Attic External power` on"]
        );
        let battery = json!({"battery": {"V": 3.0, "percent": 50}});
        assert_eq!(
            told(&[("devicepower:0", json!({}), battery)]),
            ["sensor devicepower:0-battery `Attic Battery` 50"]
        );
    }

    #[test]
    fn what_is_switched_off_in_the_app_is_left_out() {
        let is_not = || json!({"enable": false, "name": null, "type": "switch"});
        let is_there = || json!({"enable": true, "name": null, "type": "switch"});
        let zone = json!({"value": true, "num_objects": 2});
        let presence = json!({"num_objects": 0});
        let input = json!({"state": true});
        let all = |config: fn() -> Value| {
            told(&[
                ("input:0", config(), input.clone()),
                ("motion:0", config(), json!({"motion": false})),
                ("presence", config(), presence.clone()),
                ("presencezone:200", config(), zone.clone()),
            ])
        };
        assert_eq!(all(is_not), Vec::<String>::new());
        assert_eq!(
            all(is_there),
            [
                "binary_sensor input:0-input `Attic Input 0` on",
                "binary_sensor motion:0-motion `Attic Motion` off",
                "binary_sensor presence-presence_num_objects `Attic Presence` off",
                "binary_sensor presencezone:200-presencezone_state `Attic Presence` on",
                "sensor presence-presence_num_objects `Attic Detected people and things` 0",
                "sensor presencezone:200-presencezone_num_objects `Attic Detected people and things` 2",
            ]
        );
    }

    #[test]
    fn an_input_measures_or_counts_if_that_is_connected() {
        let analog = json!({"type": "analog", "xpercent": {"unit": "bar"}, "name": null});
        let count = json!({
            "type": "count", "xcounts": {"unit": "l"}, "xfreq": {"unit": "l/h"}, "name": "Pump",
        });
        let button = json!({"type": "button", "name": null});
        let counted = json!({
            "counts": {"total": 100, "xtotal": 5.0}, "freq": 2.0, "xfreq": 7.5,
        });
        let parts = [
            (
                "input:0",
                analog,
                json!({"percent": 12.5, "xpercent": 1.25}),
            ),
            ("input:1", count, counted),
            ("input:2", button.clone(), json!({"state": null})),
        ];
        assert_eq!(
            told(&parts),
            [
                "event input:2 `Attic Input 2` Pressed",
                "sensor input:0-analoginput `Attic Level 1` 12.5",
                "sensor input:0-analoginput_xpercent `Attic Level value 1` 1.25",
                "sensor input:1-counter_frequency `Attic Pump Pulse frequency` 2.0",
                "sensor input:1-counter_frequency_value `Attic Pump Pulse frequency value` 7.5",
                "sensor input:1-counter_value `Attic Pump Pulse counter value` 5.0",
                "sensor input:1-pulse_counter `Attic Pump Pulse counter` 100",
            ]
        );
        let units: Vec<Value> = all(&parts)
            .into_iter()
            .flatten()
            .filter(|thing| thing.domain == thing::SENSOR)
            .map(|thing| thing.attributes["unit_of_measurement"].clone())
            .collect();
        assert_eq!(units, ["%", "bar", "pulse", "l", "Hz", "l/h"]);
        assert_eq!(
            told(&[("input:0", button, json!({"state": null}))]),
            ["event input:0 `Attic Input` Pressed"]
        );
    }

    #[test]
    fn smoke_and_water_say_so() {
        let alarm = json!({"alarm": true, "mute": true});
        let dry = json!({"alarm": false});
        let key = format!("{LEAK}:0");
        let name = json!({"name": null});
        let mut expected = vec![
            format!("binary_sensor {LEAK}:0-{LEAK} `Attic Water leak` on"),
            format!("binary_sensor {LEAK}:0-mute `Attic Muted` on"),
            "binary_sensor smoke:0-smoke `Attic Smoke` on".to_owned(),
        ];
        let smoke = |status: &Value| ("smoke:0", name.clone(), status.clone());
        assert_eq!(
            told(&[(&key, name.clone(), alarm.clone()), smoke(&alarm)]),
            expected
        );
        expected.remove(1);
        let expected: Vec<_> = expected
            .iter()
            .map(|line| line.replace("` on", "` off"))
            .collect();
        assert_eq!(
            told(&[(&key, name.clone(), dry.clone()), smoke(&dry)]),
            expected
        );
    }

    #[test]
    fn a_blind_is_where_it_says() -> Result<(), &'static str> {
        for (state, shown) in [
            (json!("opening"), "opening"),
            (json!("closing"), "closing"),
            (json!("closed"), "closed"),
            (json!("open"), "open"),
            (json!("stopped"), "open"),
            (json!("stopped: close"), "closed"),
            (json!("stopped: open"), "open"),
            (json!(null), "unknown"),
        ] {
            for (has_position, has_slats, features) in
                [(false, false, 11), (true, false, 15), (true, true, 255)]
            {
                let config = json!({"name": null, "slat": {"enable": has_slats}});
                // Where it went last counts only if it knows nothing better.
                let last = state.as_str().and_then(|state| state.split_once(": "));
                if last.is_some() && has_position {
                    continue;
                }
                let (state, last) = last.map_or_else(
                    || (state.clone(), json!(null)),
                    |(state, last)| (json!(state), json!(last)),
                );
                let is_lost = state == "stopped" && last.is_null() && !has_position;
                let shown = if is_lost { "unknown" } else { shown };
                let position = if shown == "closed" { 0 } else { 40 };
                let mut status = json!({
                    "state": state, "pos_control": has_position, "current_pos": position,
                    "last_direction": last,
                });
                if has_slats {
                    status["slat_pos"] = json!(70);
                }
                let mut things = all(&[("cover:0", config, status)]).ok_or("no device")?;
                let blind = things.pop().ok_or("no blind")?;
                assert_eq!(blind.reading, Reading::Is(shown.to_owned()));
                let has = |name: &str| blind.attributes.get(name).cloned();
                let is_closed = (shown != "unknown").then_some(shown == "closed");
                assert_eq!(has("is_closed"), Some(json!(is_closed)));
                let is_assumed = (!has_position).then_some(json!(true));
                assert_eq!(has("assumed_state"), is_assumed);
                assert_eq!(has("supported_features"), Some(json!(features)));
                let place = has_position.then(|| json!(position));
                assert_eq!(has("current_position"), place);
                let slats = has_slats.then(|| json!(70));
                assert_eq!(has("current_tilt_position"), slats);
            }
        }
        Ok(())
    }

    #[test]
    fn a_blind_that_stands_still_at_the_bottom_is_closed() -> Result<(), &'static str> {
        for (position, shown) in [(0, "closed"), (1, "open")] {
            let status = json!({
                "state": "stopped", "pos_control": true, "current_pos": position,
            });
            let mut things = all(&[("cover:0", json!({}), status)]).ok_or("no device")?;
            let blind = things.pop().ok_or("no blind")?;
            assert_eq!(blind.reading, Reading::Is(shown.to_owned()), "{position}");
        }
        Ok(())
    }

    #[test]
    fn movement_that_nobody_looks_for_is_left_out() -> Result<(), &'static str> {
        for (settings, count) in [
            (json!({}), 1),
            (json!({"enable": true}), 1),
            (json!({"enable": false}), 0),
        ] {
            let status = json!({"motion": true});
            let things = all(&[("motion:0", settings, status)]).ok_or("no device")?;
            assert_eq!(things.len(), count);
        }
        Ok(())
    }

    #[test]
    fn a_blind_that_knows_its_position_is_closed_at_the_bottom() -> Result<(), &'static str> {
        for (state, position, shown) in [
            ("stopped", json!(0), "closed"),
            ("stopped", json!(3), "open"),
            ("closed", json!(0), "closed"),
            ("open", json!(100), "open"),
            ("opening", json!(0), "opening"),
            ("closing", json!(0), "closing"),
            ("stopped", json!(null), "open"),
        ] {
            let status = json!({
                "state": state, "pos_control": true, "current_pos": position,
                "last_direction": "open",
            });
            let config = json!({"name": null});
            let mut things = all(&[("cover:0", config, status)]).ok_or("no device")?;
            let blind = things.pop().ok_or("no blind")?;
            let what = format!("{state} at {position}");
            assert_eq!(blind.reading, Reading::Is(shown.to_owned()), "{what}");
            let is_closed = json!(shown == "closed");
            assert_eq!(blind.attributes["is_closed"], is_closed, "{what}");
        }
        Ok(())
    }

    #[test]
    fn a_light_shines_as_it_says() -> Result<(), &'static str> {
        let status = |mode: Value| {
            json!({
                "output": true, "brightness": 50, "ct": 3500, "rgb": [1, 2, 3], "white": 4,
                "mode": mode,
            })
        };
        let both = json!(["color_temp", "rgb"]);
        for (key, mode, modes, shown) in [
            ("light:0", json!(null), json!(["brightness"]), "brightness"),
            ("cct:0", json!(null), json!(["color_temp"]), "color_temp"),
            ("rgb:0", json!(null), json!(["rgb"]), "rgb"),
            ("rgbw:0", json!(null), json!(["rgbw"]), "rgbw"),
            ("rgbcct:0", json!("cct"), both.clone(), "color_temp"),
            ("rgbcct:0", json!("rgb"), both, "rgb"),
        ] {
            let config = json!({"name": null, "ct_range": [3000, 6000]});
            let mut things = all(&[(key, config, status(mode))]).ok_or("no device")?;
            let light = things.pop().ok_or("no light")?;
            let has = |name: &str| light.attributes.get(name).cloned().unwrap_or_default();
            assert_eq!(has("supported_color_modes"), modes, "{key}");
            assert_eq!(has("color_mode"), json!(shown), "{key}");
            assert_eq!(has("brightness"), json!(128), "{key}");
            assert_eq!(has("supported_features"), json!(32), "{key}");
            let is_white = shown == "color_temp";
            let kelvin = is_white.then_some(3500);
            assert_eq!(has("color_temp_kelvin"), json!(kelvin), "{key}");
            let warmest = modes[0] == json!("color_temp");
            let limits = [has("min_color_temp_kelvin"), has("max_color_temp_kelvin")];
            let expected = if warmest {
                [json!(3000), json!(6000)]
            } else {
                [json!(null), json!(null)]
            };
            assert_eq!(limits, expected, "{key}");
            let four = (shown == "rgbw").then_some([1, 2, 3, 4]);
            assert_eq!(has("rgbw_color"), json!(four), "{key}");
            if shown == "rgb" {
                assert_eq!(has("rgb_color"), json!([1, 2, 3]), "{key}");
            }
        }
        // It does not say which whites it has.
        let config = json!({"name": null});
        let mut things = all(&[("cct:0", config, status(json!(null)))]).ok_or("no device")?;
        let light = things.pop().ok_or("no light")?;
        assert_eq!(light.attributes["min_color_temp_kelvin"], json!(2700));
        assert_eq!(light.attributes["max_color_temp_kelvin"], json!(6500));
        Ok(())
    }

    #[test]
    fn a_thermostat_heats_or_cools() -> Result<(), &'static str> {
        for (kind, is_on, is_busy, state, action) in [
            ("heating", true, true, "heat", "heating"),
            ("heating", true, false, "heat", "idle"),
            ("cooling", true, true, "cool", "cooling"),
            ("cooling", false, false, "off", "idle"),
        ] {
            let status =
                json!({"enable": is_on, "output": is_busy, "target_C": 21, "current_C": 20});
            let mut things =
                all(&[("thermostat:0", json!({"type": kind}), status)]).ok_or("no device")?;
            let climate = things.pop().ok_or("no thermostat")?;
            assert_eq!(climate.reading, Reading::Is(state.to_owned()));
            assert_eq!(climate.attributes["hvac_action"], json!(action));
        }
        Ok(())
    }

    #[test]
    fn a_value_of_the_maker_is_shown_if_it_is_known() {
        let role = |role: &str| json!({"name": "x", "role": role});
        let value = || json!({"value": 4.5});
        assert_eq!(
            told(&[
                ("number:200", role("current_humidity"), value()),
                ("number:201", role("current_temperature"), value()),
                ("number:202", role("flow_rate"), value()),
                ("number:203", role("water_pressure"), value()),
                ("number:204", role("water_temperature"), value()),
                ("number:205", role("something_else"), value()),
                ("text:200", role("flow_rate"), value()),
            ]),
            [
                "sensor number:200-number_current_humidity `Attic Humidity` 4.5",
                "sensor number:201-number_current_temperature `Attic Temperature` 4.5",
                "sensor number:202-number_flow_rate `Attic Water flow` 4.5",
                "sensor number:203-number_water_pressure `Attic Water pressure` 4.5",
                "sensor number:204-number_water_temperature `Attic Water temperature` 4.5",
            ]
        );
    }

    #[test]
    fn a_value_of_the_household_is_shown_as_in_the_app() {
        let view = |view: &str| json!({"meta": {"ui": {"view": view, "unit": "l"}}, "options": ["a"], "min": 0, "max": 9});
        let is_so = || json!({"value": true});
        let (count, one, word) = (
            json!({"value": 3}),
            json!({"value": "a"}),
            json!({"value": "b"}),
        );
        assert_eq!(
            told(&[
                ("boolean:200", view("toggle"), is_so()),
                ("boolean:201", view("label"), is_so()),
                ("button:200", view("button"), json!({})),
                ("button:201", view("label"), json!({})),
                ("enum:200", view("dropdown"), one.clone()),
                ("enum:201", view("label"), one),
                ("enum:202", view("label"), word.clone()),
                ("number:200", view("field"), count.clone()),
                ("number:201", view("slider"), count.clone()),
                ("number:202", view("progressbar"), count),
                ("text:200", view("field"), word.clone()),
                ("text:201", view("label"), word),
            ]),
            [
                "binary_sensor boolean:201-boolean_generic `Attic Switch 201` on",
                "button button:200-button_generic `Attic Button 200` unknown",
                "number number:200-number_generic `Attic Number 200` 3",
                "number number:201-number_generic `Attic Number 201` 3",
                "select enum:200-enum_generic `Attic Choice 200` a",
                "sensor enum:201-enum_generic `Attic Choice 201` a",
                // It is none of those there are.
                "sensor enum:202-enum_generic `Attic Choice 202` unknown",
                "sensor number:202-number_generic `Attic Number 202` 3",
                "sensor text:201-text_generic `Attic Text 201` b",
                "switch boolean:200-boolean_generic `Attic Switch 200` on",
                "text text:200-text_generic `Attic Text 200` b",
            ]
        );
        let (_, (_, field)) = made("number", &view("field"), None);
        assert_eq!((&field["mode"], &field["step"]), (&json!("box"), &json!(1)));
        assert_eq!(field["unit_of_measurement"], json!("l"));
        let (_, (reading, _)) = made("text", &view("field"), None);
        assert_eq!(reading, Reading::Is("unknown".to_owned()));
        let (_, (_, text)) = made("text", &view("field"), Some(&json!("a")));
        assert_eq!(text.get("unit_of_measurement"), None);
    }

    #[test]
    fn a_relay_says_what_is_wrong_if_it_measures() {
        let config = || json!({"name": "Pump"});
        let plain = json!({"output": null});
        assert_eq!(
            told(&[("switch:0", config(), plain)]),
            ["switch switch:0 `Attic Pump` unknown"]
        );
        let status = json!({"output": false, "apower": 0.0, "errors": ["overvoltage"]});
        assert_eq!(
            told(&[("switch:0", config(), status)]),
            [
                "binary_sensor switch:0-overcurrent `Attic Pump Overcurrent` off",
                "binary_sensor switch:0-overpower `Attic Pump Overload` off",
                "binary_sensor switch:0-overtemp `Attic Pump Overheating` off",
                "binary_sensor switch:0-overvoltage `Attic Pump Overvoltage` on",
                "sensor switch:0-power `Attic Pump Power` 0.0",
                "switch switch:0 `Attic Pump` off",
            ]
        );
    }
}

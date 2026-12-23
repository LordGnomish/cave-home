// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.5.2 homeassistant/components/shelly/{sensor,binary_sensor,switch,light,cover,climate,event,number,select,text,update,entity,utils}.py
//! What a device of the second generation or later has, as things of the home:
//! which entities, with which unique ids, names, classes and units.
//!
//! Home Assistant hides some of them until somebody asks for them. The home has
//! no such thing yet, so voltage, current and the energy of each phase are
//! there, and what is only about the device itself (its own temperature, how
//! well it receives the network, how long it has been on) is left out.

use super::known::Known;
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

/// The components that are lights (`All_LIGHT_TYPES`), with the name of their
/// method and what they are called.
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
/// the component behind it, but for a relay and a blind.
const POWER: [Row; 5] = [
    ("power", &["apower"], measure::POWER),
    ("voltage", &["voltage"], measure::VOLTAGE),
    ("current", &["current"], measure::CURRENT),
    ("energy", &["aenergy", "total"], measure::ENERGY),
    ("ret_energy", &["ret_aenergy", "total"], RETURNED),
];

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

const OBJECTS: Measure = Measure::plain(words::OBJECTS, None);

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
    view.lights();
    view.covers();
    view.meters();
    view.sensors();
    view.alarms();
    view.inputs();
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
                manufacturer: Some("Shelly".to_owned()),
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
        if !is_there {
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

    /// What it uses and what can be wrong with it.
    fn powers(&mut self, place: &Place, key: &str, suffix: &str) {
        for row in POWER {
            self.measured(place, key, suffix, row);
        }
    }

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
            self.troubles(&place, key);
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
                self.powers(&place, key, &format!("_{kind}"));
            }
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
            let state = match text(status, &["state"]) {
                Some("opening") => "opening",
                Some("closing") => "closing",
                Some("closed") => "closed",
                Some(_) => "open",
                None => thing::UNKNOWN,
            };
            let place_of = |name: &str| at(status, &[name]).and_then(Value::as_i64);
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
                let place = self.whole();
                let name = format!("{} {}", place.name, self.word(words::BRIGHTNESS));
                let shown = attributes(json!({"device_class": "enum", "options": options}));
                let shown = (Reading::Is(level.to_owned()), shown);
                let unique_id = format!("{key}-illuminance_illumination");
                self.add(thing::SENSOR, &place, name, &unique_id, shown);
            }
        }
        for (_, key) in known.parts("voltmeter") {
            let unit = text(known.settings(key), &["xvoltage", "unit"]);
            self.converted(
                key,
                "xvoltage",
                "voltmeter_value",
                words::VOLTMETER_VALUE,
                unit,
            );
        }
    }

    /// A value the household has the device work out, in a unit of its own.
    fn converted(&mut self, key: &str, field: &str, id: &str, word: Words, unit: Option<&str>) {
        let path = field.split('.').collect::<Vec<_>>();
        let status = &self.known.status[key];
        let Some(value) = at(status, &path) else {
            return;
        };
        let measure = Measure::plain(word, None);
        let mut shown = measure.attributes();
        if let Some(unit) = unit {
            shown.insert("unit_of_measurement".to_owned(), json!(unit));
        }
        let kind = key.split_once(':').map_or(key, |(kind, _)| kind);
        let (place, number) = self.one_of(key, kind);
        let name = format!("{} {}{number}", place.name, self.word(word));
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
        let presence = &known.status["presence"];
        if presence.is_object() && known.settings("presence")["enable"] != json!(false) {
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
                    let is_on = at(&known.status, &[key, "state"]).and_then(Value::as_bool);
                    let shown = attributes(json!({"device_class": "power"}));
                    let shown = (Reading::on_off(is_on), shown);
                    let name = format!("{} {own}", place.name);
                    let unique_id = format!("{key}-input");
                    self.add(thing::BINARY_SENSOR, &place, name, &unique_id, shown);
                }
                Some("analog") => {
                    let unit = text(settings, &["xpercent", "unit"]);
                    self.converted(key, "percent", "analoginput", words::LEVEL, Some("%"));
                    self.converted(
                        key,
                        "xpercent",
                        "analoginput_xpercent",
                        words::LEVEL_VALUE,
                        unit,
                    );
                }
                Some("count") => {
                    let unit = |name: &str| text(settings, &[name, "unit"]);
                    let (total, frequency) = (unit("xcounts"), unit("xfreq"));
                    for (field, id, word, unit) in [
                        (
                            "counts.total",
                            "pulse_counter",
                            words::PULSE_COUNTER,
                            Some("pulse"),
                        ),
                        (
                            "counts.xtotal",
                            "counter_value",
                            words::PULSE_COUNTER_VALUE,
                            total,
                        ),
                        ("freq", "counter_frequency", words::FREQUENCY, Some("Hz")),
                        (
                            "xfreq",
                            "counter_frequency_value",
                            words::FREQUENCY_VALUE,
                            frequency,
                        ),
                    ] {
                        self.converted(key, field, id, word, unit);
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
            ("number", words::NUMBER),
            ("enum", words::ENUM),
            ("text", words::TEXT),
        ] {
            for (id, key) in known.parts(kind) {
                let settings = known.settings(key);
                let value = at(&known.status, &[key, "value"]);
                let place = self.whole();
                let role = text(settings, &["role"]).unwrap_or("generic");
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
            let warmth = Warmth {
                modes: vec!["off", mode],
                range: (*WALL.start(), *WALL.end()),
                step: 0.5,
                features: thing::CLIMATE_TARGET | thing::CLIMATE_OFF | thing::CLIMATE_ON,
                now: number(status, &["current_C"]),
                target: number(status, &["target_C"]),
                humidity: number(&known.status[format!("humidity:{id}")], &["rh"]),
                action: if is_yes(status, &["output"]) {
                    busy
                } else {
                    "idle"
                },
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
                    connections: vec![("bluetooth".to_owned(), address.to_owned())],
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

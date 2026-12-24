// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.12.3 homeassistant/components/shelly/{sensor,binary_sensor,switch,light,cover,climate,event,number,update,entity,utils,const}.py
//! What a device of the first generation has, as things of the home: which
//! entities, with which unique ids, names, classes and units.

use super::known::{Block, Known};
use super::target::{COLDEST, Kind, Lamp, Target, WARMEST};
use crate::models;
use crate::thing::{
    self, Blind, Measure, PLATFORM, Reading, Shine, Thing, Warmth, attributes, measure, version,
    with_colons,
};
use crate::value::{at, byte, plain, text, whole};
use crate::words::{self, Language, Words};
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::{Value, json};

/// The models that differ from the others in something (`const.py`).
const BULB: &str = "SHBLB-1";
const BULB_RGBW: &str = "SHCB-1";
const RGBW2: &str = "SHRGBW2";
const THREE_PHASES: &str = "SHEM-3";
const ONE_L: &str = "SHSW-L";
const THREE_INPUTS: &str = "SHIX3-1";
const BUTTONS: [&str; 2] = ["SHBTN-1", "SHBTN-2"];
const WITH_TRANSITION: [&str; 6] = ["SHBDUO-1", BULB_RGBW, "SHDM-1", "SHDM-2", RGBW2, "SHVIN-1"];

const EFFECTS: [&str; 4] = ["Off", "Meteor Shower", "Gradual Change", "Flash"];
const BULB_EFFECTS: [&str; 7] = [
    "Off",
    "Meteor Shower",
    "Gradual Change",
    "Flash",
    "Breath",
    "On/Off Gradual",
    "Red/Green Change",
];

/// The presses a button tells (`INPUTS_EVENTS_DICT`), and what they are called
/// in the home.
pub const PRESSES: [(&str, &str); 6] = [
    ("S", "single"),
    ("SS", "double"),
    ("SSS", "triple"),
    ("L", "long"),
    ("SL", "single_long"),
    ("LS", "long_single"),
];

/// How a device counts what it has used.
const WATT_MINUTES: f64 = 1.0 / 60.0;
const AS_IT_IS: f64 = 1.0;

/// What a kind of block measures: the kind, the name of the value, what it is
/// by, and what it says when it does not know it.
type Row = (&'static str, &'static str, Measure, f64, f64);

/// What no device says: this value is always known.
const ALWAYS: f64 = f64::MAX;

const SENSORS: [Row; 26] = [
    ("device", "battery", measure::BATTERY, AS_IT_IS, -1.0),
    ("device", "power", measure::POWER, AS_IT_IS, -1.0),
    ("device", "voltage", measure::VOLTAGE, AS_IT_IS, -1.0),
    ("device", "energy", measure::ENERGY, WATT_MINUTES, -1.0),
    (
        "device",
        "neutralCurrent",
        measure::CURRENT.called(words::NEUTRAL_CURRENT),
        AS_IT_IS,
        -1.0,
    ),
    ("relay", "power", measure::POWER, AS_IT_IS, -1.0),
    ("relay", "energy", measure::ENERGY, WATT_MINUTES, -1.0),
    ("light", "power", measure::POWER, AS_IT_IS, -1.0),
    ("light", "energy", measure::ENERGY, WATT_MINUTES, -1.0),
    ("roller", "rollerPower", measure::POWER, AS_IT_IS, -1.0),
    (
        "roller",
        "rollerEnergy",
        measure::ENERGY,
        WATT_MINUTES,
        -1.0,
    ),
    // One that gives energy back has a power below 0.
    ("emeter", "power", measure::POWER, AS_IT_IS, ALWAYS),
    ("emeter", "voltage", measure::VOLTAGE, AS_IT_IS, -1.0),
    ("emeter", "current", measure::CURRENT, AS_IT_IS, -1.0),
    (
        "emeter",
        "powerFactor",
        measure::POWER_FACTOR,
        AS_IT_IS,
        ALWAYS,
    ),
    ("emeter", "energy", measure::ENERGY, AS_IT_IS, -1.0),
    (
        "emeter",
        "energyReturned",
        measure::ENERGY.called(words::ENERGY_RETURNED),
        AS_IT_IS,
        -1.0,
    ),
    ("sensor", "temp", measure::TEMPERATURE, AS_IT_IS, 999.0),
    ("sensor", "extTemp", measure::TEMPERATURE, AS_IT_IS, 999.0),
    ("sensor", "humidity", measure::HUMIDITY, AS_IT_IS, 999.0),
    ("sensor", "luminosity", measure::ILLUMINANCE, AS_IT_IS, -1.0),
    (
        "sensor",
        "tilt",
        Measure::plain(words::TILT, Some("°")),
        AS_IT_IS,
        -1.0,
    ),
    (
        "sensor",
        "concentration",
        Measure::plain(words::GAS_CONCENTRATION, Some("ppm")),
        AS_IT_IS,
        -1.0,
    ),
    ("adc", "adc", measure::VOLTAGE, AS_IT_IS, -1.0),
    ("sensor", "power", measure::POWER, AS_IT_IS, -1.0),
    ("sensor", "voltage", measure::VOLTAGE, AS_IT_IS, -1.0),
];

/// What a kind of block says is so or is not.
const STATES: [(&str, &str, Words, &str); 9] = [
    ("device", "overtemp", words::OVERHEATING, "problem"),
    ("device", "overpower", words::OVERPOWERING, "problem"),
    ("light", "overpower", words::OVERPOWERING, "problem"),
    ("relay", "overpower", words::OVERPOWERING, "problem"),
    ("sensor", "dwIsOpened", words::DOOR, "opening"),
    ("sensor", crate::gen2::things::LEAK, words::LEAK, "moisture"),
    ("sensor", "smoke", words::SMOKE, "smoke"),
    ("sensor", "vibration", words::VIBRATION, "vibration"),
    ("sensor", "motion", words::MOTION, "motion"),
];

/// Everything `known` has, as things of the home. `address` is where a browser
/// finds it.
pub fn things(known: &Known, address: &str, language: Language) -> Vec<Thing> {
    let mut view = View {
        known,
        address,
        language,
        things: Vec::new(),
    };
    view.update();
    for block in &known.blocks {
        match block.kind.as_str() {
            "relay" => view.relay(block),
            "light" => view.light(block),
            "roller" => view.blind(block),
            _ => {}
        }
        view.measured(block);
        view.states(block);
        view.input(block);
    }
    view.thermostat();
    view.things
}

/// The buttons that were pressed between `before` and `now`: their unique ids
/// without the MAC address, their numbers and the kinds of the presses.
pub fn presses(before: Option<&Known>, now: &Known) -> Vec<(String, usize, &'static str)> {
    let mut presses = Vec::new();
    for block in &now.blocks {
        let Some(count) = now.number(block, "inputEventCnt") else {
            continue;
        };
        let known = before.and_then(|before| before.number(block, "inputEventCnt"));
        let is_new = known.map_or_else(
            // A button with a battery is only heard when somebody presses it.
            || BUTTONS.contains(&now.info.model.as_str()) && woke_by_button(now),
            |known| (known - count).abs() > f64::EPSILON,
        );
        let kind = now.value(block, "inputEvent").and_then(Value::as_str);
        let kind = PRESSES.iter().find(|(name, _)| Some(*name) == kind);
        if let Some((_, kind)) = kind.filter(|_| is_new) {
            let number = block.channel.unwrap_or(0) + 1;
            presses.push((format!("{}-{number}", block.name()), number, *kind));
        }
    }
    presses
}

fn woke_by_button(known: &Known) -> bool {
    let reasons = known
        .first("wakeupEvent")
        .and_then(|block| known.value(block, "wakeupEvent"));
    reasons == Some(&json!(["button"]))
}

struct View<'a> {
    known: &'a Known,
    address: &'a str,
    language: Language,
    things: Vec<Thing>,
}

struct Place {
    device: DeviceInfo,
    name: String,
    /// Whether it is a part of a device with several.
    is_part: bool,
}

impl<'a> View<'a> {
    const fn word(&self, words: Words) -> &'static str {
        self.language.of(words)
    }

    fn whole(&self) -> Place {
        let info = &self.known.info;
        let name = self.known.name();
        Place {
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), info.mac.clone())],
                connections: vec![("mac".to_owned(), with_colons(&info.mac))],
                manufacturer: Some("Shelly".to_owned()),
                model: Some(models::name(&info.model).unwrap_or(&info.model).to_owned()),
                name: Some(name.clone()),
                sw_version: Some(readable(&info.firmware)),
                hw_version: Some("gen1".to_owned()),
                configuration_url: Some(format!("http://{}", self.address)),
                ..DeviceInfo::default()
            },
            name,
            is_part: false,
        }
    }

    /// The settings of the channel of `block`.
    fn settings(&self, block: &Block) -> &Value {
        &self.known.settings[format!("{}s", block.kind)][block.channel.unwrap_or(0)]
    }

    /// Where `block` belongs: a device with several channels has a part for
    /// each of them (`get_block_device_info`).
    fn place(&self, block: &Block) -> Place {
        let info = &self.known.info;
        let count = match block.kind.as_str() {
            "relay" | "light" if !self.known.is_roller() => info.outputs,
            "emeter" => info.meters,
            _ => 1,
        };
        let whole = self.whole();
        if count < 2 {
            return whole;
        }
        let number = block.channel.unwrap_or(0);
        let name = text(self.settings(block), &["name"]).map_or_else(
            || {
                let (word, number) = if info.model == THREE_PHASES {
                    let letter = ["A", "B", "C"].get(number).copied().unwrap_or("?");
                    (words::PHASE, letter.to_owned())
                } else {
                    (words::CHANNEL, (number + 1).to_string())
                };
                format!("{} {} {number}", whole.name, self.word(word))
            },
            str::to_owned,
        );
        let id = format!("{}-{}", info.mac, block.name());
        Place {
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), id)],
                connections: Vec::new(),
                name: Some(name.clone()),
                sw_version: None,
                hw_version: None,
                via_device: whole.device.identifiers.into_iter().next(),
                ..whole.device
            },
            name,
            is_part: true,
        }
    }

    /// ` 2` for the second of several blocks that have `value` and belong to
    /// the device itself.
    fn number(&self, block: &Block, value: &str, place: &Place) -> String {
        let blocks = self.known.blocks.iter();
        let same: Vec<&Block> = blocks
            .filter(|one| one.kind == block.kind && self.known.value(one, value).is_some())
            .collect();
        let line = same.iter().position(|one| *one == block);
        line.filter(|_| same.len() > 1 && !place.is_part)
            .map_or_else(String::new, |line| format!(" {}", line + 1))
    }

    fn add(
        &mut self,
        domain: &'static str,
        place: Place,
        name: String,
        unique_id: &str,
        (reading, attributes): (Reading, Attributes),
    ) -> Option<&mut Thing> {
        self.things.push(Thing {
            domain,
            unique_id: format!("{}-{unique_id}", self.known.info.mac),
            name,
            device: place.device,
            reading,
            attributes,
            target: None,
        });
        self.things.last_mut()
    }

    /// An update of a device that is always there; one that sleeps does not
    /// say.
    fn update(&mut self) {
        let update = &self.known.status["update"];
        if !update.is_object() || self.known.sleeps().is_some() {
            return;
        }
        let version = |name: &str| text(update, &[name]).map(readable);
        let (installed, latest) = (version("old_version"), version("new_version"));
        let shown = thing::update(installed.as_deref(), latest.as_deref());
        let place = self.whole();
        let name = format!("{} {}", place.name, self.word(words::FIRMWARE));
        self.add(thing::UPDATE, place, name, "fwupdate", shown);
    }

    fn relay(&mut self, block: &Block) {
        let known = self.known;
        if known.is_roller() || known.value(block, "output").is_none() {
            return;
        }
        let is_on = known.is_yes(block, "output");
        // `is_block_channel_type_light`
        let kind = text(self.settings(block), &["appliance_type"]).unwrap_or_default();
        let (domain, shown) = if kind.to_lowercase().starts_with("light") {
            let shine = Shine {
                is_on,
                modes: vec!["onoff"],
                mode: "onoff",
                ..Shine::default()
            };
            (thing::LIGHT, shine.attributes())
        } else {
            (thing::SWITCH, Attributes::new())
        };
        let shown = (Reading::on_off(Some(is_on)), shown);
        self.whole_block(domain, block, shown, "relay", Kind::Relay);
    }

    /// Add what a block is as a whole.
    fn whole_block(
        &mut self,
        domain: &'static str,
        block: &Block,
        shown: (Reading, Attributes),
        path: &str,
        kind: Kind,
    ) {
        let place = self.place(block);
        let name = place.name.clone();
        let target = Target {
            block: block.name(),
            path: format!("{path}/{}", block.channel.unwrap_or(0)),
            kind,
        };
        if let Some(thing) = self.add(domain, place, name, &block.name(), shown) {
            thing.target = Some(thing::Target::Gen1(target));
        }
    }

    fn light(&mut self, block: &Block) {
        let known = self.known;
        if known.value(block, "output").is_none() {
            return;
        }
        let kind = known.info.model.as_str();
        let has_colors = ["red", "green", "blue"].iter().all(|name| block.has(name));
        let has_white = has_colors && [BULB, RGBW2].contains(&kind);
        let has_whites = block.has("colorTemp");
        let warmest = if has_colors { 3000 } else { 2700 };
        let has_level = block.has("brightness") || block.has("gain");
        let effects: &'static [&'static str] = if kind == BULB {
            &BULB_EFFECTS
        } else {
            &EFFECTS
        };
        let says = known.value(block, "mode").and_then(Value::as_str);
        let is_color = says.map_or(has_colors, |mode| mode == "color");
        let lamp = Lamp {
            levels: ["brightness", "gain"]
                .into_iter()
                .filter(|name| block.has(name))
                .collect(),
            has_transition: WITH_TRANSITION.contains(&kind),
            has_colors,
            has_white,
            whites: has_whites.then_some((warmest, 6500)),
            effects: block.has("effect").then_some(effects),
            mode: [BULB, BULB_RGBW].contains(&kind).then_some(if is_color {
                "color"
            } else {
                "white"
            }),
        };
        let color = if has_white { "rgbw" } else { "rgb" };
        let mut modes = Vec::new();
        if has_whites {
            modes.push("color_temp");
        }
        if has_colors {
            modes.push(color);
        }
        if modes.is_empty() {
            modes.push(if has_level { "brightness" } else { "onoff" });
        }
        let mode = match (is_color, has_whites) {
            (true, _) => color,
            (false, true) => "color_temp",
            (false, false) if has_level => "brightness",
            _ => "onoff",
        };
        let is_on = known.is_yes(block, "output");
        let level = known.number(block, if is_color { "gain" } else { "brightness" });
        let part = |name: &str| known.number(block, name);
        let rgb = part("red").zip(part("green")).zip(part("blue"));
        let transition = if lamp.has_transition {
            thing::TRANSITION
        } else {
            0
        };
        let effect = part("effect").and_then(|place| {
            let place = usize::try_from(whole(place)).ok()?;
            effects.get(place).copied()
        });
        let shine = Shine {
            is_on,
            modes,
            mode,
            features: transition
                | if lamp.effects.is_some() {
                    thing::EFFECT
                } else {
                    0
                },
            brightness: level.map(thing::from_percent),
            kelvin: part("colorTemp")
                .and_then(|kelvin| u32::try_from(whole(kelvin)).ok())
                .map(|kelvin| kelvin.clamp(warmest, 6500)),
            whites: lamp.whites,
            rgb: rgb.map(|((red, green), blue)| (byte(red), byte(green), byte(blue))),
            white: part("white").map(byte),
            effects: lamp
                .effects
                .map(|effects| effects.iter().map(ToString::to_string).collect()),
            effect: effect.map(str::to_owned),
        };
        // This one has another path for each of its two forms.
        let path = match text(&known.settings, &["mode"]) {
            Some(mode) if kind == RGBW2 => mode,
            _ => "light",
        };
        let shown = (Reading::on_off(Some(is_on)), shine.attributes());
        self.whole_block(thing::LIGHT, block, shown, path, Kind::Light(lamp));
    }

    fn blind(&mut self, block: &Block) {
        let known = self.known;
        let Some(moves) = known.value(block, "roller").and_then(Value::as_str) else {
            return;
        };
        let has_position = self.settings(block)["positioning"] == json!(true);
        let position = known.number(block, "rollerPos").map(whole);
        // One that has never measured its way is parked at 101, and knows where
        // it went last.
        let is_closed = if has_position {
            position.map(|position| position == 0)
        } else {
            known.went(block).map(|way| way == "close")
        };
        let state = match (moves, is_closed) {
            ("open", _) => "opening",
            ("close", _) => "closing",
            (_, Some(true)) => "closed",
            (_, Some(false)) => "open",
            (_, None) => thing::UNKNOWN,
        };
        let features = if has_position {
            thing::COVER_BASE | thing::COVER_POSITION
        } else {
            thing::COVER_BASE
        };
        let blind = Blind {
            state,
            features,
            // -1 is one it does not know.
            position: position.filter(|position| has_position && *position >= 0),
            tilt: None,
            is_assumed: !has_position,
        };
        let shown = (Reading::Is(state.to_owned()), blind.attributes());
        self.whole_block(
            thing::COVER,
            block,
            shown,
            "roller",
            Kind::Blind { has_position },
        );
    }

    fn measured(&mut self, block: &Block) {
        let known = self.known;
        for (kind, name, measure, factor, unknown) in SENSORS {
            if kind != block.kind {
                continue;
            }
            let Some(value) = known.value(block, name) else {
                continue;
            };
            if name == "battery" && at(&known.settings, &["external_power"]) == Some(&json!(1)) {
                continue;
            }
            // The sensor of a thermostat is part of it.
            if name == "temp" && block.has("targetTemp") {
                continue;
            }
            let is_broken =
                ["extTemp", "humidity"].contains(&name) && known.is_yes(block, "sensorError");
            let is_known = value
                .as_f64()
                .is_some_and(|value| (value - unknown).abs() > f64::EPSILON);
            let reading = if is_known && !is_broken {
                let value = if (factor - AS_IT_IS).abs() > f64::EPSILON {
                    &json!(value.as_f64().map(|value| value * factor))
                } else {
                    value
                };
                measure.state(Some(value))
            } else {
                Reading::Away
            };
            let place = self.place(block);
            let number = self.number(block, name, &place);
            let title = format!("{} {}{number}", place.name, self.word(measure.name));
            let unique_id = format!("{}-{name}", block.name());
            let shown = (reading, measure.attributes());
            self.add(thing::SENSOR, place, title, &unique_id, shown);
        }
    }

    fn states(&mut self, block: &Block) {
        for (kind, name, word, class) in STATES {
            if kind == block.kind {
                let value = self.known.value(block, name);
                if let Some(value) = value.and_then(Value::as_f64).or_else(|| {
                    let is_so = value?.as_bool()?;
                    Some(if is_so { 1.0 } else { 0.0 })
                }) {
                    // -1 is a sensor that does not know it.
                    let is_known = value >= 0.0;
                    self.is_so(block, (name, word, class), is_known.then_some(value > 0.0));
                }
            }
        }
        if block.kind == "sensor" {
            if let Some(gas) = self.known.value(block, "gas").and_then(plain) {
                let is_there = ["mild", "heavy"].contains(&gas.as_str());
                self.is_so(block, ("gas", words::GAS, "gas"), Some(is_there));
            }
        }
    }

    fn is_so(&mut self, block: &Block, what: (&str, Words, &str), is_on: Option<bool>) {
        let (name, word, class) = what;
        let place = self.place(block);
        let number = self.number(block, name, &place);
        let title = format!("{} {}{number}", place.name, self.word(word));
        let reading = is_on.map_or(Reading::Away, |is_on| Reading::on_off(Some(is_on)));
        let shown = (reading, attributes(json!({"device_class": class})));
        let unique_id = format!("{}-{name}", block.name());
        self.add(thing::BINARY_SENSOR, place, title, &unique_id, shown);
    }

    /// The switch or the button on the wall.
    fn input(&mut self, block: &Block) {
        let known = self.known;
        let kind = self.kind_of_input(block);
        let is_button = kind.is_some_and(|kind| kind.starts_with("momentary"));
        let model = known.info.model.as_str();
        if known.value(block, "input").is_some() && !is_button {
            let is_on = known.is_yes(block, "input");
            self.input_named(block, "input", |view, place, name| {
                let shown = attributes(json!({"device_class": "power"}));
                let shown = (Reading::on_off(Some(is_on)), shown);
                let unique_id = format!("{}-input", block.name());
                view.add(thing::BINARY_SENSOR, place, name, &unique_id, shown);
            });
        }
        let has_presses = block.has("inputEvent") && block.has("inputEventCnt");
        if has_presses && (is_button || kind == Some("detached")) {
            let types: Vec<&str> = PRESSES
                .iter()
                .map(|(_, name)| *name)
                .filter(|name| match model {
                    THREE_INPUTS => true,
                    model if BUTTONS.contains(&model) => !name.contains('_'),
                    _ => ["single", "long"].contains(name),
                })
                .collect();
            self.input_named(block, "inputEventCnt", |view, place, name| {
                let shown = json!({"device_class": "button", "event_types": types});
                let shown = (Reading::Pressed, attributes(shown));
                let number = block.channel.unwrap_or(0) + 1;
                let unique_id = format!("{}-{number}", block.name());
                view.add(thing::EVENT, place, name, &unique_id, shown);
            });
        }
    }

    /// Add an input by its own name, or by its number.
    fn input_named(
        &mut self,
        block: &Block,
        value: &str,
        add: impl FnOnce(&mut Self, Place, String),
    ) {
        let place = self.place(block);
        let own = text(self.settings(block), &["name"]).filter(|_| block.kind == "input");
        let word = if BUTTONS.contains(&self.known.info.model.as_str()) {
            words::BUTTON
        } else {
            words::INPUT
        };
        let name = own.map_or_else(
            || {
                let number = self.number(block, value, &place);
                format!("{} {}{number}", place.name, self.word(word))
            },
            |own| format!("{} {own}", place.name),
        );
        add(self, place, name);
    }

    /// What is connected to the input of `block`, as the household has set it
    /// up (`is_block_momentary_input`).
    fn kind_of_input(&self, block: &Block) -> Option<&'a str> {
        let known = self.known;
        let settings = &known.settings;
        let model = known.info.model.as_str();
        if BUTTONS.contains(&model) {
            return Some("momentary");
        }
        if self.known.is_roller() {
            return text(&settings["rollers"][0], &["button_type"]);
        }
        let channels = ["relays", "lights", "inputs"]
            .iter()
            .filter_map(|name| settings[*name].as_array())
            .find(|list| !list.is_empty())?;
        let number = block.channel.unwrap_or(0);
        if model == ONE_L {
            let name = format!("btn{}_type", number + 1);
            return text(&channels[0], &[&name]);
        }
        // Some devices have several inputs and the settings of one.
        text(&channels[number.min(channels.len() - 1)], &["btn_type"])
    }

    /// The valve of a radiator.
    fn thermostat(&mut self) {
        let known = self.known;
        let (Some(block), Some(device)) = (known.first("targetTemp"), known.first("valveError"))
        else {
            return;
        };
        let degrees = |name: &str| known.number(block, name).filter(|degrees| *degrees < 999.0);
        let target = degrees("targetTemp");
        let mode = known.number(device, "mode").map(whole);
        let is_off = mode.is_none() || target.is_none_or(|target| target <= COLDEST);
        let settings = &known.settings["thermostats"][block.channel.unwrap_or(0)];
        let own = at(settings, &["schedule_profile_names"]).and_then(Value::as_array);
        let own = own.into_iter().flatten().filter_map(Value::as_str);
        let presets: Vec<String> = std::iter::once("none")
            .chain(own)
            .map(str::to_owned)
            .collect();
        let preset = usize::try_from(mode.unwrap_or(0)).ok();
        let preset = preset.and_then(|place| presets.get(place)).cloned();
        let warmth = Warmth {
            modes: vec!["off", "heat"],
            range: (COLDEST, WARMEST),
            step: 0.5,
            features: thing::CLIMATE_TARGET
                | thing::CLIMATE_PRESET
                | thing::CLIMATE_OFF
                | thing::CLIMATE_ON,
            now: degrees("temp"),
            target,
            humidity: None,
            action: if is_off {
                "off"
            } else if known.is_yes(device, "status") {
                "heating"
            } else {
                "idle"
            },
            presets: Some((presets.clone(), preset)),
        };
        let is_broken = known.is_yes(device, "valveError");
        let reading = if is_broken {
            Reading::Away
        } else {
            Reading::Is(if is_off { "off" } else { "heat" }.to_owned())
        };
        let kind = Kind::Thermostat {
            last: known.warm.unwrap_or(20.0),
            presets,
            is_fahrenheit: at(settings, &["target_t", "units"]) == Some(&json!("F")),
        };
        self.whole_block(
            thing::CLIMATE,
            block,
            (reading, warmth.attributes()),
            "thermostat",
            kind,
        );
        if let Some(position) = known.value(device, "valvePos") {
            let is_known = position.as_f64().is_some_and(|position| position >= 0.0);
            let reading = if is_known && !is_broken {
                Reading::of(plain(position))
            } else {
                Reading::Away
            };
            let shown = attributes(json!({
                "min": 0, "max": 100, "step": 1, "mode": "slider", "unit_of_measurement": "%",
            }));
            let place = self.whole();
            let name = format!("{} {}", place.name, self.word(words::VALVE_POSITION));
            let unique_id = format!("{}-valvePos", device.name());
            let target = Target {
                block: device.name(),
                path: format!("thermostat/{}", block.channel.unwrap_or(0)),
                kind: Kind::Valve,
            };
            if let Some(valve) = self.add(thing::NUMBER, place, name, &unique_id, (reading, shown))
            {
                valve.target = Some(thing::Target::Gen1(target));
            }
        }
    }
}

/// `1.14.0` for `20230913-112003/v1.14.0-gcb84623`.
fn readable(firmware: &str) -> String {
    version(firmware).map_or_else(
        || firmware.to_owned(),
        |[one, two, three]| format!("{one}.{two}.{three}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen1::known::{Info, blocks};

    /// A device of this model with one block that has this value.
    fn device(model: &str, block: &str, name: &str, value: &Value) -> Option<Known> {
        let info = Info::read(&json!({
            "type": model, "mac": "00005E005311", "fw": "20230913-112003/v1.14.0-gcb84623",
        }))?;
        let described = json!({
            "blk": [{"I": 1, "D": block}], "sen": [{"I": 2, "D": name, "L": 1}],
        });
        let settings = json!({"name": "Attic"});
        let mut known = Known::new(info, settings, json!({}), blocks(&described)?);
        known.is_now(&json!({"G": [[0, 2, value]]}));
        Some(known)
    }

    /// The only thing of it: its name, its state, its class and its unit.
    fn shown(block: &str, name: &str, value: &Value) -> Option<(String, Reading, Value, Value)> {
        let known = device("SHXX-1", block, name, value)?;
        let mut things = things(&known, "192.0.2.10", Language::English);
        let thing = things.pop().filter(|_| things.is_empty())?;
        assert_eq!(thing.unique_id, format!("00005E005311-{block}-{name}"));
        let link = thing.device.configuration_url;
        assert_eq!(link.as_deref(), Some("http://192.0.2.10"));
        let has = |name: &str| thing.attributes.get(name).cloned().unwrap_or_default();
        Some((
            thing.name,
            thing.reading,
            has("device_class"),
            has("unit_of_measurement"),
        ))
    }

    #[test]
    fn every_value_has_its_name_its_class_and_its_unit() -> Result<(), String> {
        let energy = ("energy", "kWh", "0.002");
        let (power, voltage) = (("power", "W", "120"), ("voltage", "V", "120"));
        let current = ("current", "A", "120");
        let warm = ("temperature", "°C", "120");
        let percent = |class| (class, "%", "120");
        for (block, name, title, (class, unit, state), unknown) in [
            ("device", "battery", "Battery", percent("battery"), Some(-1)),
            ("device", "power", "Power", power, Some(-1)),
            ("device", "voltage", "Voltage", voltage, Some(-1)),
            ("device", "energy", "Energy", energy, Some(-1)),
            (
                "device",
                "neutralCurrent",
                "Neutral current",
                current,
                Some(-1),
            ),
            ("relay_0", "power", "Power", power, Some(-1)),
            ("relay_0", "energy", "Energy", energy, Some(-1)),
            ("light_0", "power", "Power", power, Some(-1)),
            ("light_0", "energy", "Energy", energy, Some(-1)),
            ("roller_0", "rollerPower", "Power", power, Some(-1)),
            ("roller_0", "rollerEnergy", "Energy", energy, Some(-1)),
            ("emeter_0", "power", "Power", power, None),
            ("emeter_0", "voltage", "Voltage", voltage, Some(-1)),
            ("emeter_0", "current", "Current", current, Some(-1)),
            (
                "emeter_0",
                "powerFactor",
                "Power factor",
                ("power_factor", "", "120"),
                None,
            ),
            (
                "emeter_0",
                "energy",
                "Energy",
                ("energy", "kWh", "0.12"),
                Some(-1),
            ),
            (
                "emeter_0",
                "energyReturned",
                "Energy returned",
                ("energy", "kWh", "0.12"),
                Some(-1),
            ),
            ("sensor_0", "temp", "Temperature", warm, Some(999)),
            ("sensor_0", "extTemp", "Temperature", warm, Some(999)),
            (
                "sensor_0",
                "humidity",
                "Humidity",
                percent("humidity"),
                Some(999),
            ),
            (
                "sensor_0",
                "luminosity",
                "Light level",
                ("illuminance", "lx", "120"),
                Some(-1),
            ),
            ("sensor_0", "tilt", "Tilt", ("", "°", "120"), Some(-1)),
            (
                "sensor_0",
                "concentration",
                "Gas concentration",
                ("", "ppm", "120"),
                Some(-1),
            ),
            ("sensor_0", "power", "Power", power, Some(-1)),
            ("sensor_0", "voltage", "Voltage", voltage, Some(-1)),
            ("adc_0", "adc", "Voltage", voltage, Some(-1)),
        ] {
            let what = || format!("{block} {name}");
            let or_null = |text: &str| {
                if text.is_empty() {
                    json!(null)
                } else {
                    json!(text)
                }
            };
            let expected = |reading| {
                let title = format!("Attic {title}");
                (title, reading, or_null(class), or_null(unit))
            };
            let found = shown(block, name, &json!(120)).ok_or_else(what)?;
            assert_eq!(found, expected(Reading::Is(state.to_owned())), "{}", what());
            // What it says when it does not know it, and what others say then.
            for value in [-1, 999] {
                let (_, reading, ..) = shown(block, name, &json!(value)).ok_or_else(what)?;
                let is_away = reading == Reading::Away;
                assert_eq!(is_away, unknown == Some(value), "{} {value}", what());
            }
        }
        Ok(())
    }

    #[test]
    fn what_is_so_or_not_has_its_class() -> Result<(), String> {
        let leak = crate::gen2::things::LEAK;
        for (block, name, title, class) in [
            ("device", "overtemp", "Overheating", "problem"),
            ("device", "overpower", "Overload", "problem"),
            ("light_0", "overpower", "Overload", "problem"),
            ("relay_0", "overpower", "Overload", "problem"),
            ("sensor_0", "dwIsOpened", "Door", "opening"),
            ("sensor_0", leak, "Water leak", "moisture"),
            ("sensor_0", "smoke", "Smoke", "smoke"),
            ("sensor_0", "vibration", "Vibration", "vibration"),
            ("sensor_0", "motion", "Motion", "motion"),
        ] {
            for (value, reading) in [
                (json!(1), Reading::on_off(Some(true))),
                (json!(0), Reading::on_off(Some(false))),
                (json!(true), Reading::on_off(Some(true))),
                (json!(false), Reading::on_off(Some(false))),
                (json!(-1), Reading::Away),
            ] {
                let what = || format!("{block} {name} {value}");
                let found = shown(block, name, &value).ok_or_else(what)?;
                let expected = (format!("Attic {title}"), reading, json!(class), json!(null));
                assert_eq!(found, expected, "{}", what());
            }
        }
        for (gas, is_there) in [
            ("none", false),
            ("mild", true),
            ("heavy", true),
            ("test", false),
        ] {
            let found = shown("sensor_0", "gas", &json!(gas)).ok_or("no gas")?;
            assert_eq!(found.1, Reading::on_off(Some(is_there)), "{gas}");
            assert_eq!(found.2, json!("gas"));
        }
        Ok(())
    }

    #[test]
    fn the_first_count_of_a_button_is_a_press_if_that_has_woken_it() -> Result<(), &'static str> {
        for (model, reason, count) in [
            ("SHBTN-2", json!(["button"]), 1),
            ("SHBTN-2", json!(["periodic"]), 0),
            ("SHIX3-1", json!(["button"]), 0),
        ] {
            let info = Info::read(&json!({"type": model, "mac": "00005E005311"}));
            let described = blocks(&json!({
                "blk": [{"I": 1, "D": "input_0"}, {"I": 2, "D": "device"}],
                "sen": [
                    {"I": 3, "D": "inputEvent", "L": 1}, {"I": 4, "D": "inputEventCnt", "L": 1},
                    {"I": 5, "D": "wakeupEvent", "L": 2},
                ],
            }));
            let (info, described) = (info.ok_or("no device")?, described.ok_or("no blocks")?);
            let before = Known::new(info, json!({}), json!({}), described);
            let mut now = before.clone();
            now.is_now(&json!({"G": [[0, 3, "SS"], [0, 4, 7], [0, 5, reason]]}));
            let found = presses(Some(&before), &now);
            let press = ("input_0-1".to_owned(), 1, "double");
            assert_eq!(found, vec![press; count], "{model} {reason}");
            assert_eq!(presses(Some(&now), &now), []);
        }
        Ok(())
    }

    /// A device with this block and these values.
    fn known(model: &str, settings: Value, block: &str, values: &Value) -> Option<Known> {
        let info = Info::read(&json!({"type": model, "mac": "00005E005311"}))?;
        let values: Vec<(&String, &Value)> = values.as_object()?.iter().collect();
        let named = values.iter().enumerate();
        let named = named.map(|(id, (name, _))| json!({"I": id, "D": name, "L": 9}));
        let described = json!({"blk": [{"I": 9, "D": block}], "sen": named.collect::<Vec<_>>()});
        let mut known = Known::new(info, settings, json!({}), blocks(&described)?);
        let said = values.iter().enumerate();
        let said = said.map(|(id, (_, value))| json!([0, id, value]));
        known.is_now(&json!({"G": said.collect::<Vec<_>>()}));
        Some(known)
    }

    /// The only thing it has.
    fn only(model: &str, settings: Value, block: &str, values: &Value) -> Option<Thing> {
        let known = known(model, settings, block, values)?;
        let mut things = things(&known, "192.0.2.10", Language::English);
        things.pop().filter(|_| things.is_empty())
    }

    #[test]
    fn a_blind_moves_or_is_somewhere() -> Result<(), &'static str> {
        for (moves, position, state) in [
            ("open", 0, "opening"),
            ("close", 100, "closing"),
            ("stop", 0, "closed"),
            ("stop", 1, "open"),
            ("stop", 100, "open"),
            ("stop", -1, "open"),
        ] {
            let settings = json!({"mode": "roller", "rollers": [{"positioning": true}]});
            let values = json!({"roller": moves, "rollerPos": position});
            let thing = only("SHSW-25", settings, "roller_0", &values).ok_or("no blind")?;
            assert_eq!(thing.reading, Reading::Is(state.to_owned()));
            let shown = &thing.attributes;
            assert_eq!(shown["is_closed"], json!(state == "closed"));
            assert_eq!(shown["supported_features"], json!(15));
            assert_eq!(shown.get("assumed_state"), None);
            let known = (position >= 0).then(|| json!(position));
            assert_eq!(shown.get("current_position"), known.as_ref());
        }
        Ok(())
    }

    #[test]
    fn a_blind_without_a_position_is_where_it_went() -> Result<(), &'static str> {
        for (moves, last, state) in [
            ("stop", "close", "closed"),
            ("stop", "open", "open"),
            // Nobody has moved it since it has power.
            ("stop", "", "unknown"),
            // What it does now is newer than what it has written down.
            ("open", "close", "opening"),
            ("close", "open", "closing"),
        ] {
            let settings = json!({"mode": "roller", "rollers": [{"positioning": false}]});
            // It is parked there.
            let values = json!({"roller": moves, "rollerPos": 101});
            let mut known = known("SHSW-25", settings, "roller_0", &values).ok_or("no device")?;
            known.status = json!({"rollers": [{"last_direction": last}]});
            known.is_now(&json!({"G": []}));
            let blind = things(&known, "192.0.2.10", Language::English).pop();
            let blind = blind.ok_or("no blind")?;
            assert_eq!(blind.reading, Reading::Is(state.to_owned()));
            let shown = &blind.attributes;
            let is_closed = (state != "unknown").then_some(state == "closed");
            assert_eq!(shown["is_closed"], json!(is_closed));
            assert_eq!(shown["supported_features"], json!(11));
            assert_eq!(shown["assumed_state"], json!(true));
            assert_eq!(shown.get("current_position"), None);
        }
        Ok(())
    }

    #[test]
    fn a_lamp_is_white_or_coloured_or_only_bright() -> Result<(), &'static str> {
        let bulb = |mode: &str| {
            json!({
                "output": 1, "red": 1, "green": 2, "blue": 3, "gain": 100, "brightness": 20,
                "colorTemp": 2000, "effect": 0, "mode": mode,
            })
        };
        let kinds = json!(["color_temp", "rgb"]);
        for (model, values, modes, mode, brightness, features) in [
            ("SHCB-1", bulb("color"), &kinds, "rgb", json!(255), 36),
            ("SHCB-1", bulb("white"), &kinds, "color_temp", json!(51), 36),
            // It has a white next to its colours.
            (
                "SHBLB-1",
                json!({
                    "output": 1, "red": 1, "green": 2, "blue": 3, "white": 4, "gain": 100,
                }),
                &json!(["rgbw"]),
                "rgbw",
                json!(255),
                0,
            ),
            (
                "SHBDUO-1",
                json!({"output": 1, "brightness": 20, "colorTemp": 4000}),
                &json!(["color_temp"]),
                "color_temp",
                json!(51),
                32,
            ),
            (
                "SHVIN-1",
                json!({"output": 1, "brightness": 20}),
                &json!(["brightness"]),
                "brightness",
                json!(51),
                32,
            ),
            (
                "SHXX-1",
                json!({"output": 1}),
                &json!(["onoff"]),
                "onoff",
                json!(null),
                0,
            ),
        ] {
            let thing = only(model, json!({}), "light_0", &values).ok_or(model)?;
            let shown = thing.attributes;
            assert_eq!(shown["supported_color_modes"], *modes, "{model}");
            assert_eq!(shown["color_mode"], json!(mode), "{model}");
            assert_eq!(shown["supported_features"], json!(features), "{model}");
            let has = |name: &str| shown.get(name).cloned().unwrap_or_default();
            assert_eq!(has("brightness"), brightness, "{model}");
            let kelvin = match (model, mode) {
                ("SHCB-1", "color_temp") => json!(3000),
                (_, "color_temp") => json!(4000),
                _ => json!(null),
            };
            assert_eq!(has("color_temp_kelvin"), kelvin, "{model}");
            let whites = match model {
                "SHCB-1" => json!(3000),
                "SHBDUO-1" => json!(2700),
                _ => json!(null),
            };
            assert_eq!(has("min_color_temp_kelvin"), whites, "{model}");
            let Some(thing::Target::Gen1(target)) = thing.target else {
                return Err("nothing to tell it");
            };
            assert_eq!(target.path, "light/0");
        }
        // One that has nothing to say has no lamp.
        assert_eq!(
            only("SHVIN-1", json!({}), "light_0", &json!({"brightness": 20})),
            None
        );
        Ok(())
    }
}

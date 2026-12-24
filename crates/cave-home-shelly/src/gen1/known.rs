// SPDX-License-Identifier: Apache-2.0
//! Everything a device of the first generation has said about itself.
//!
//! It describes itself as blocks, `relay_0` say, each with some values
//! (`/cit/d`), and then tells the values by their numbers (`/cit/s`). The
//! settings and the rest are at `/settings` and `/status`.

use super::target::COLDEST;
use crate::thing::mac;
use crate::value::{Fields, LONGEST_SLEEP, at, is_yes, size, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// How many blocks and values a device may have. The largest one has a tenth
/// of them.
const BLOCKS: usize = 64;
const VALUES: usize = 512;

/// How long a value may be. The longest ones are a few words.
const LONGEST: usize = 256;

/// The valve of a radiator, which keeps saying that its settings have changed
/// (`coordinator.py`).
const VALVE: &str = "SHTRV-01";

/// What a device is (`/shelly`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    /// In capital letters and without colons.
    pub mac: String,
    pub model: String,
    /// `20230913-112003/v1.14.0-gcb84623`
    pub firmware: String,
    /// Whether it wants a password.
    pub is_locked: bool,
    pub outputs: u64,
    pub meters: u64,
    pub inputs: Option<u64>,
}

/// The day of the first software that describes itself over HTTP, version 1.10
/// (`GEN1_HTTP_CIT_D_MIN_FIRMWARE_DATE` of aioshelly).
const FIRST_DAY: u32 = 20_210_302;

impl Info {
    pub fn read(said: &Value) -> Option<Self> {
        let count = |name: &str| at(said, &[name]).and_then(Value::as_u64);
        Some(Self {
            mac: mac(text(said, &["mac"])?)?,
            model: text(said, &["type"])?.to_owned(),
            firmware: text(said, &["fw"]).unwrap_or_default().to_owned(),
            is_locked: is_yes(said, &["auth"]),
            outputs: count("num_outputs").unwrap_or(1),
            meters: count("num_emeters").unwrap_or(1),
            inputs: count("num_inputs"),
        })
    }

    pub fn is_new_enough(&self) -> bool {
        let day = self
            .firmware
            .get(..8)
            .and_then(|day| day.parse::<u32>().ok());
        day.is_none_or(|day| day >= FIRST_DAY)
    }
}

/// A part of a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    /// `relay`
    pub kind: String,
    pub channel: Option<usize>,
    /// The numbers of its values, by their names.
    values: BTreeMap<String, u64>,
}

impl Block {
    /// `relay_0`
    pub fn name(&self) -> String {
        self.channel.map_or_else(
            || self.kind.clone(),
            |channel| format!("{}_{channel}", self.kind),
        )
    }

    /// Whether it can have a value of this name.
    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }
}

/// The blocks in a description, `None` if it is none.
pub fn blocks(said: &Value) -> Option<Vec<Block>> {
    let list = |name: &str| at(said, &[name]).and_then(Value::as_array);
    let (parts, values) = (list("blk")?, list("sen")?);
    if parts.len() > BLOCKS || values.len() > VALUES {
        return None;
    }
    let mut blocks = Vec::new();
    for part in parts {
        let number = part["I"].as_u64()?;
        let name = part["D"].as_str()?;
        let (kind, channel) = name
            .split_once('_')
            .map_or((name, None), |(kind, channel)| (kind, channel.parse().ok()));
        let mut block = Block {
            kind: kind.to_owned(),
            channel,
            values: BTreeMap::new(),
        };
        for value in values {
            let links = &value["L"];
            let is_of_this = links.as_u64() == Some(number)
                || links
                    .as_array()
                    .is_some_and(|links| links.contains(&json!(number)));
            // Temperatures are there twice.
            let is_odd = value["U"] == json!("F");
            let (Some(name), Some(id)) = (value["D"].as_str(), value["I"].as_u64()) else {
                continue;
            };
            if is_of_this && !is_odd {
                block.values.entry(name.to_owned()).or_insert(id);
            }
        }
        blocks.push(block);
    }
    Some(blocks)
}

/// What a device is, how it is set up, and how it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub info: Info,
    pub settings: Value,
    pub status: Value,
    pub blocks: Vec<Block>,
    /// The values, by their numbers.
    values: BTreeMap<u64, Value>,
    /// How warm its room was to be when it was not off.
    pub warm: Option<f64>,
}

impl Known {
    pub const fn new(info: Info, settings: Value, status: Value, blocks: Vec<Block>) -> Self {
        Self {
            info,
            settings,
            status,
            blocks,
            values: BTreeMap::new(),
            warm: None,
        }
    }

    pub fn name(&self) -> String {
        let own = text(&self.settings, &["name"]);
        let own = own.or_else(|| text(&self.settings, &["device", "hostname"]));
        own.map_or_else(|| format!("shelly-{}", self.info.mac), str::to_owned)
    }

    /// The same with nothing in it that the home does not show.
    pub fn for_file(&self) -> Self {
        const SHOWN: [&str; 11] = [
            "name",
            "device",
            "mode",
            "sleep_mode",
            "coiot",
            "relays",
            "lights",
            "inputs",
            "rollers",
            "thermostats",
            "external_power",
        ];
        let settings = self.settings.as_object().into_iter().flatten();
        let settings: Fields = settings
            .filter(|(name, _)| SHOWN.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        Self {
            settings: Value::Object(settings),
            status: Value::Null,
            ..self.clone()
        }
    }

    /// What it calls itself in the network.
    pub fn hostname(&self) -> String {
        let own = text(&self.settings, &["device", "hostname"]);
        own.map_or_else(|| self.name(), str::to_owned)
    }

    /// Keep the values that `before` had: the settings have changed and not
    /// they.
    pub fn keep(&mut self, before: &Self) {
        self.values.clone_from(&before.values);
        self.warm = before.warm;
    }

    /// Take the values in a message, `false` if there are none in it.
    pub fn is_now(&mut self, said: &Value) -> bool {
        let Some(values) = at(said, &["G"]).and_then(Value::as_array) else {
            return false;
        };
        for value in values {
            let Some([_, id, value]) = value.as_array().and_then(|value| value.first_chunk())
            else {
                continue;
            };
            if let Some(id) = id.as_u64() {
                self.set(id, value.clone());
            }
        }
        self.remember();
        true
    }

    fn set(&mut self, id: u64, value: Value) {
        let has_room = self.values.len() < VALUES || self.values.contains_key(&id);
        if has_room && size(&value) <= LONGEST {
            self.values.insert(id, value);
        }
    }

    /// What `block` has for `name`, `None` if it has not said it.
    pub fn value(&self, block: &Block, name: &str) -> Option<&Value> {
        let value = self.values.get(block.values.get(name)?)?;
        (!value.is_null()).then_some(value)
    }

    pub fn number(&self, block: &Block, name: &str) -> Option<f64> {
        self.value(block, name)?.as_f64()
    }

    pub fn is_yes(&self, block: &Block, name: &str) -> bool {
        self.value(block, name)
            .is_some_and(|value| is_yes(value, &[]))
    }

    /// The first block that can have a value of this name.
    pub fn first(&self, name: &str) -> Option<&Block> {
        self.blocks.iter().find(|block| block.has(name))
    }

    /// How often it wakes up, `None` if it does not sleep
    /// (`get_block_device_sleep_period`, `components/shelly/utils.py`).
    pub fn sleeps(&self) -> Option<Duration> {
        let sleep = at(&self.settings, &["sleep_mode"])?;
        let period = sleep["period"].as_u64()?;
        let minutes = if sleep["unit"] == json!("h") {
            period.checked_mul(60)?
        } else {
            period
        };
        (minutes > 0).then(|| Duration::from_secs(minutes.saturating_mul(60)).min(LONGEST_SLEEP))
    }

    /// How often it tells how it is.
    pub fn tells(&self) -> Duration {
        let period = at(&self.settings, &["coiot", "update_period"]).and_then(Value::as_u64);
        Duration::from_secs(period.filter(|period| *period > 0).unwrap_or(15)).min(LONGEST_SLEEP)
    }

    /// How often its settings have changed.
    pub fn revision(&self) -> Option<u64> {
        let block = self.first("cfgChanged")?;
        // The valve says so for no reason.
        self.value(block, "cfgChanged")?
            .as_u64()
            .filter(|_| self.info.model != VALVE)
    }

    /// Whether it works a blind and not two relays.
    pub fn is_roller(&self) -> bool {
        text(&self.settings, &["mode"]) == Some("roller")
    }

    /// Take what it says at `/status`: the values in the places in which each
    /// kind of block has them there. This is the way to the values of a device
    /// whose messages do not arrive.
    pub fn learn(&mut self, status: Value) {
        let mut found = Vec::new();
        for block in &self.blocks {
            for (name, id) in &block.values {
                if let Some(value) = in_status(&status, block, name) {
                    found.push((*id, value));
                }
            }
        }
        for (id, value) in found {
            self.set(id, value);
        }
        self.status = status;
        self.remember();
    }

    /// Which way the blind `block` went last, `None` if it does not know that
    /// either.
    pub fn went(&self, block: &Block) -> Option<&str> {
        let blind = self.status.get("rollers")?.get(block.channel?)?;
        text(blind, &["last_direction"])
    }

    /// The blind `channel` goes this `way`. Only `/status` says that, and is not
    /// asked for each time.
    fn goes(&mut self, channel: usize, way: &Value) {
        let blinds = self.status.get_mut("rollers");
        let blind = blinds.and_then(|blinds| blinds.get_mut(channel));
        if let Some(blind) = blind.and_then(Value::as_object_mut) {
            blind.insert("last_direction".to_owned(), way.clone());
        }
    }

    /// Keep how warm it was to be, for when it is switched on again, and which
    /// way a blind went.
    fn remember(&mut self) {
        let is_way = |way: &&Value| ["open", "close"].iter().any(|known| way == known);
        let blinds = self.blocks.iter().filter(|block| block.kind == "roller");
        let moves: Vec<(usize, Value)> = blinds
            .filter_map(|block| {
                let way = self.value(block, "roller").filter(is_way)?;
                Some((block.channel?, way.clone()))
            })
            .collect();
        for (channel, way) in moves {
            self.goes(channel, &way);
        }
        let target = self
            .first("targetTemp")
            .and_then(|block| self.number(block, "targetTemp"));
        if let Some(target) = target.filter(|target| *target > COLDEST && *target < 999.0) {
            self.warm = Some(target);
        }
    }

    /// Take what a block says of itself in its answer to a command.
    pub fn is_answered(&mut self, name: &str, said: &Value) {
        let Some(block) = self.blocks.iter().find(|block| block.name() == name) else {
            return;
        };
        let found: Vec<(u64, Value)> = block
            .values
            .iter()
            .filter_map(|(name, id)| Some((*id, at(said, &[in_answer(name)?])?.clone())))
            .collect();
        let channel = block.channel.filter(|_| block.kind == "roller");
        for (id, value) in found {
            self.set(id, value);
        }
        if let (Some(channel), Some(way)) = (channel, at(said, &["last_direction"])) {
            self.goes(channel, way);
        }
        self.remember();
    }
}

/// What a value of a block is called in the answers of a relay, a light and a
/// blind.
fn in_answer(name: &str) -> Option<&str> {
    Some(match name {
        "output" => "ison",
        "colorTemp" => "temp",
        "roller" => "state",
        "rollerPos" => "current_pos",
        "rollerPower" => "power",
        "brightness" | "gain" | "red" | "green" | "blue" | "white" | "effect" | "mode"
        | "overpower" => name,
        _ => return None,
    })
}

/// A temperature with its unit, in degrees Celsius.
fn celsius(said: &Value) -> Option<Value> {
    let value = at(said, &["value"])?;
    if at(said, &["units"]) == Some(&json!("F")) {
        return Some(json!((value.as_f64()? - 32.0) / 1.8));
    }
    Some(value.clone())
}

/// Where the value `name` of `block` is in what a device says at `/status`.
fn in_status(status: &Value, block: &Block, name: &str) -> Option<Value> {
    let channel = block.channel.unwrap_or(0);
    let of = |list: &str, name: &str| at(&status[list][channel], &[name]).cloned();
    let one = |path: &[&str]| at(status, path).cloned();
    let input = |name: &str| match name {
        "input" => of("inputs", "input"),
        "inputEvent" => of("inputs", "event"),
        "inputEventCnt" => of("inputs", "event_cnt"),
        _ => None,
    };
    let measured = |name: &str| match name {
        "power" => of("meters", "power"),
        "energy" | "rollerEnergy" => of("meters", "total"),
        _ => None,
    };
    match block.kind.as_str() {
        "relay" => in_answer(name).map_or_else(
            || measured(name).or_else(|| input(name)),
            |field| of("relays", field),
        ),
        "light" => in_answer(name).map_or_else(|| measured(name), |field| of("lights", field)),
        "roller" => in_answer(name).map_or_else(|| measured(name), |field| of("rollers", field)),
        "emeter" => {
            let field = match name {
                "energy" => "total",
                "energyReturned" => "total_returned",
                "powerFactor" => "pf",
                name => name,
            };
            of("emeters", field)
        }
        "input" => input(name),
        "sensor" => match name {
            "temp" => celsius(&of("thermostats", "tmp")?),
            "targetTemp" => celsius(&of("thermostats", "target_t")?),
            "extTemp" => one(&["ext_temperature", &channel.to_string(), "tC"])
                .or_else(|| one(&["tmp", "tC"]))
                .or_else(|| celsius(&status["tmp"])),
            "humidity" => one(&["ext_humidity", &channel.to_string(), "hum"])
                .or_else(|| one(&["hum", "value"])),
            "luminosity" => one(&["lux", "value"]),
            "tilt" => one(&["accel", "tilt"]),
            "vibration" => one(&["sensor", "vibration"]).or_else(|| one(&["accel", "vibration"])),
            "motion" => one(&["sensor", "motion"]),
            "motionActive" => one(&["sensor", "active"]),
            "dwIsOpened" => text(status, &["sensor", "state"]).map(|state| json!(state == "open")),
            // `smoke` and the sensor for water are there by their own names.
            name => input(name).or_else(|| one(&[name])),
        },
        "device" => match name {
            "battery" => one(&["bat", "value"]),
            "deviceTemp" => one(&["tmp", "tC"]).or_else(|| one(&["temperature"])),
            "overtemp" => one(&["overtemperature"]),
            "cfgChanged" => one(&["cfg_changed_cnt"]),
            "valvePos" => of("thermostats", "pos"),
            "power" | "energy" => measured(name),
            name => input(name).or_else(|| one(&[name])),
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay() -> Value {
        json!({
            "blk": [{"I": 1, "D": "relay_0"}, {"I": 2, "D": "device"}],
            "sen": [
                {"I": 11, "T": "S", "D": "output", "R": "0/1", "L": 1},
                {"I": 12, "T": "P", "D": "power", "U": "W", "R": ["0/3500", "-1"], "L": [1]},
                {"I": 21, "T": "T", "D": "deviceTemp", "U": "F", "R": "0", "L": 2},
                {"I": 22, "T": "T", "D": "deviceTemp", "U": "C", "R": "0", "L": 2},
                {"I": 23, "T": "EVC", "D": "cfgChanged", "R": "U16", "L": 2},
            ],
        })
    }

    fn known() -> Option<Known> {
        let info = Info::read(&json!({
            "type": "SHSW-PM", "mac": "00005E005311", "auth": false,
            "fw": "20230913-112003/v1.14.0-gcb84623",
        }))?;
        Some(Known::new(info, json!({}), json!({}), blocks(&relay())?))
    }

    #[test]
    fn a_block_has_its_values_by_name() -> Result<(), &'static str> {
        let mut known = known().ok_or("nothing is known")?;
        assert!(known.is_now(&json!({"G": [[0, 11, 1], [0, 12, 40.5], [0, 22, 31.0], [0], 7]})));
        let relay = known.blocks[0].clone();
        assert_eq!(
            (relay.name(), relay.channel),
            ("relay_0".to_owned(), Some(0))
        );
        assert_eq!(known.value(&relay, "output"), Some(&json!(1)));
        assert_eq!(known.number(&relay, "power"), Some(40.5));
        assert_eq!(known.value(&relay, "energy"), None);
        assert_eq!(known.number(&known.blocks[1], "deviceTemp"), Some(31.0));
        assert!(!known.is_now(&json!({"blk": []})));
        Ok(())
    }

    #[test]
    fn values_are_also_in_the_status_and_in_an_answer() -> Result<(), &'static str> {
        let mut known = known().ok_or("nothing is known")?;
        known.learn(json!({
            "relays": [{"ison": true}], "meters": [{"power": 12.0}],
            "tmp": {"tC": 30.5}, "cfg_changed_cnt": 4,
        }));
        let relay = known.blocks[0].clone();
        assert_eq!(known.value(&relay, "output"), Some(&json!(true)));
        assert_eq!(known.number(&relay, "power"), Some(12.0));
        assert_eq!(known.number(&known.blocks[1], "deviceTemp"), Some(30.5));
        assert_eq!(known.revision(), Some(4));
        known.is_answered("relay_0", &json!({"ison": false, "source": "http"}));
        assert_eq!(known.value(&relay, "output"), Some(&json!(false)));
        assert_eq!(known.number(&relay, "power"), Some(12.0));
        Ok(())
    }

    #[test]
    fn a_description_that_is_none_is_not_taken() {
        let many: Vec<Value> = (0..1000)
            .map(|id| json!({"I": id, "D": "x", "L": 1}))
            .collect();
        for said in [
            json!({"blk": []}),
            json!({"blk": [{"D": "relay_0"}], "sen": []}),
            json!({"blk": [{"I": 1, "D": "relay_0"}], "sen": many}),
        ] {
            assert_eq!(blocks(&said), None);
        }
    }

    #[test]
    fn it_sleeps_for_minutes_or_hours() -> Result<(), &'static str> {
        let mut known = known().ok_or("nothing is known")?;
        assert_eq!(known.sleeps(), None);
        for (mode, seconds) in [
            (json!({"period": 12, "unit": "h"}), Some(43_200)),
            (json!({"period": 10, "unit": "m"}), Some(600)),
            (json!({"period": 0, "unit": "m"}), None),
            // No longer than a month.
            (json!({"period": u64::MAX, "unit": "m"}), Some(2_678_400)),
        ] {
            known.settings = json!({"sleep_mode": mode});
            assert_eq!(known.sleeps().map(|period| period.as_secs()), seconds);
        }
        Ok(())
    }

    #[test]
    fn software_that_does_not_describe_itself_is_too_old() -> Result<(), &'static str> {
        let mut info = known().ok_or("nothing is known")?.info;
        assert!(info.is_new_enough());
        info.firmware = "20200827-070450/v1.8.3@4a8bc427".to_owned();
        assert!(!info.is_new_enough());
        Ok(())
    }

    #[test]
    fn each_kind_of_block_has_its_values_in_the_status() {
        let leak = crate::gen2::things::LEAK;
        let status = json!({
            "relays": [{}, {"ison": true, "overpower": false}],
            "lights": [{}, {
                "ison": true, "temp": 3000, "gain": 10, "brightness": 20, "red": 1, "green": 2,
                "blue": 3, "white": 4, "effect": 5, "mode": "white",
            }],
            "rollers": [{}, {"state": "open", "current_pos": 70, "power": 40.0}],
            "meters": [{"power": 2.0}, {"power": 7.5, "total": 60}],
            "emeters": [{}, {
                "power": 8.0, "total": 9.0, "total_returned": 10.0, "pf": 0.5, "voltage": 230.0,
            }],
            "inputs": [{}, {"input": 1, "event": "L", "event_cnt": 3}],
            "thermostats": [{}, {
                "tmp": {"value": 68.0, "units": "F"}, "target_t": {"value": 21.0, "units": "C"},
                "pos": 33.0,
            }],
            "ext_temperature": {"1": {"tC": 5.5}}, "ext_humidity": {"1": {"hum": 44.0}},
            "tmp": {"value": 19.0, "units": "C", "tC": 19.5}, "hum": {"value": 60.0},
            "lux": {"value": 300}, "accel": {"tilt": 12, "vibration": 1},
            "sensor": {"motion": true, "active": true, "state": "open"},
            "bat": {"value": 88}, "overtemperature": true, "cfg_changed_cnt": 6, "smoke": true,
            leak: false, "voltage": 231.0,
        });
        for (kind, channel, name, value) in [
            ("relay", 1, "output", json!(true)),
            ("relay", 1, "overpower", json!(false)),
            ("relay", 1, "power", json!(7.5)),
            ("relay", 1, "energy", json!(60)),
            ("relay", 1, "input", json!(1)),
            ("relay", 1, "inputEvent", json!("L")),
            ("relay", 1, "inputEventCnt", json!(3)),
            ("light", 1, "output", json!(true)),
            ("light", 1, "colorTemp", json!(3000)),
            ("light", 1, "gain", json!(10)),
            ("light", 1, "brightness", json!(20)),
            ("light", 1, "white", json!(4)),
            ("light", 1, "effect", json!(5)),
            ("light", 1, "mode", json!("white")),
            ("light", 1, "power", json!(7.5)),
            ("roller", 1, "roller", json!("open")),
            ("roller", 1, "rollerPos", json!(70)),
            ("roller", 1, "rollerPower", json!(40.0)),
            ("roller", 1, "rollerEnergy", json!(60)),
            ("emeter", 1, "power", json!(8.0)),
            ("emeter", 1, "energy", json!(9.0)),
            ("emeter", 1, "energyReturned", json!(10.0)),
            ("emeter", 1, "powerFactor", json!(0.5)),
            ("emeter", 1, "voltage", json!(230.0)),
            ("input", 1, "input", json!(1)),
            ("sensor", 1, "temp", json!(20.0)),
            ("sensor", 1, "targetTemp", json!(21.0)),
            ("sensor", 1, "extTemp", json!(5.5)),
            ("sensor", 0, "extTemp", json!(19.5)),
            ("sensor", 1, "humidity", json!(44.0)),
            ("sensor", 0, "humidity", json!(60.0)),
            ("sensor", 0, "luminosity", json!(300)),
            ("sensor", 0, "tilt", json!(12)),
            ("sensor", 0, "vibration", json!(1)),
            ("sensor", 0, "motion", json!(true)),
            ("sensor", 0, "motionActive", json!(true)),
            ("sensor", 0, "dwIsOpened", json!(true)),
            ("sensor", 0, "smoke", json!(true)),
            ("sensor", 0, leak, json!(false)),
            ("sensor", 1, "inputEventCnt", json!(3)),
            ("device", 0, "battery", json!(88)),
            ("device", 0, "deviceTemp", json!(19.5)),
            ("device", 0, "overtemp", json!(true)),
            ("device", 0, "cfgChanged", json!(6)),
            ("device", 1, "valvePos", json!(33.0)),
            ("device", 0, "power", json!(2.0)),
            ("device", 0, "voltage", json!(231.0)),
        ] {
            let block = Block {
                kind: kind.to_owned(),
                channel: Some(channel),
                values: BTreeMap::new(),
            };
            let found = in_status(&status, &block, name);
            assert_eq!(found, Some(value), "{kind}_{channel} {name}");
        }
        // Some have only one of the forms.
        let sensor = Block {
            kind: "sensor".to_owned(),
            channel: Some(0),
            values: BTreeMap::new(),
        };
        let status = json!({"tmp": {"value": 50.0, "units": "F"}, "sensor": {"vibration": false}});
        for (name, value) in [("extTemp", json!(10.0)), ("vibration", json!(false))] {
            assert_eq!(in_status(&status, &sensor, name), Some(value), "{name}");
        }
    }

    #[test]
    fn it_tells_how_it_is_every_quarter_of_a_minute() -> Result<(), &'static str> {
        let mut known = known().ok_or("nothing is known")?;
        for (settings, seconds) in [
            (json!({}), 15),
            (json!({"coiot": {"update_period": 60}}), 60),
            (json!({"coiot": {"update_period": 0}}), 15),
            (json!({"coiot": {"update_period": u64::MAX}}), 2_678_400),
        ] {
            known.settings = settings;
            assert_eq!(known.tells().as_secs(), seconds);
        }
        Ok(())
    }

    #[test]
    fn new_settings_leave_the_values_as_they_are() -> Result<(), &'static str> {
        let mut before = known().ok_or("nothing is known")?;
        before.is_now(&json!({"G": [[0, 11, 1]]}));
        before.warm = Some(21.0);
        let mut now = known().ok_or("nothing is known")?;
        now.keep(&before);
        assert_eq!(now.value(&now.blocks[0], "output"), Some(&json!(1)));
        assert_eq!(now.warm, Some(21.0));
        Ok(())
    }

    #[test]
    fn a_device_has_only_so_many_values() -> Result<(), &'static str> {
        let mut known = known().ok_or("nothing is known")?;
        let values: Vec<Value> = (0..2000).map(|id| json!([0, id, 1])).collect();
        known.is_now(&json!({"G": values}));
        assert_eq!(known.values.len(), VALUES);
        // Those that it has go on changing.
        known.is_now(&json!({"G": [[0, 11, 0]]}));
        assert_eq!(known.values.get(&11), Some(&json!(0)));
        let parts = |count: usize| {
            let parts: Vec<Value> = (0..count).map(|id| json!({"I": id, "D": "x"})).collect();
            blocks(&json!({"blk": parts, "sen": []})).map(|blocks| blocks.len())
        };
        assert_eq!((parts(BLOCKS), parts(BLOCKS + 1)), (Some(BLOCKS), None));
        Ok(())
    }

    #[test]
    fn a_value_is_no_book() -> Result<(), &'static str> {
        let mut known = known().ok_or("nothing is known")?;
        known.is_now(&json!({"G": [[0, 11, 1], [0, 12, "x".repeat(10_000)]]}));
        assert_eq!(known.values.len(), 1);
        Ok(())
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Everything a device of the first generation has said about itself.
//!
//! It describes itself as blocks, `relay_0` say, each with some values
//! (`/cit/d`), and then tells the values by their numbers (`/cit/s`). The
//! settings and the rest are at `/settings` and `/status`.

use super::target::COLDEST;
use crate::thing::mac;
use crate::value::{Fields, at, is_yes, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// How many blocks and values a device may have. The largest one has a tenth
/// of them.
const BLOCKS: usize = 64;
const VALUES: usize = 512;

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
        if self.values.len() < VALUES || self.values.contains_key(&id) {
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
        (minutes > 0).then(|| Duration::from_secs(minutes.saturating_mul(60)))
    }

    /// How often it tells how it is.
    pub fn tells(&self) -> Duration {
        let period = at(&self.settings, &["coiot", "update_period"]).and_then(Value::as_u64);
        Duration::from_secs(period.filter(|period| *period > 0).unwrap_or(15))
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

    /// Keep how warm it was to be, for when it is switched on again.
    fn remember(&mut self) {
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
        for (id, value) in found {
            self.set(id, value);
        }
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
        "relay" => match in_answer(name) {
            Some(field) => of("relays", field),
            None => measured(name).or_else(|| input(name)),
        },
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
}

// SPDX-License-Identifier: Apache-2.0
//! What the maker's API says about a device, and how it takes a command.
//!
//! A device is a list of features. Each has a name, properties with a value and
//! a unit, and commands with the limits of what they take. The names and their
//! properties are those of `PyViCare` (Apache-2.0,
//! `PyViCareHeatPump.py`, `PyViCareHeatingDevice.py`, `PyViCareDevice.py`).

use super::super::entities::{one_line, preset};
use super::super::looks::QUIET_LEVELS;
use super::super::orders::NotDone;
use super::super::point::{Limits, Point, Reading, Readings, Takes, Value, What, plain};
use super::super::pump::Write;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// No device has more circuits or compressors in here.
const PARTS: u8 = 8;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feature {
    #[serde(rename = "feature")]
    name: String,
    #[serde(default = "yes")]
    is_enabled: bool,
    #[serde(default)]
    properties: BTreeMap<String, Property>,
    #[serde(default)]
    commands: BTreeMap<String, Command>,
}

const fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
struct Property {
    #[serde(default)]
    value: Json,
    #[serde(default)]
    unit: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Command {
    #[serde(default)]
    params: BTreeMap<String, Param>,
}

#[derive(Debug, Clone, Deserialize)]
struct Param {
    #[serde(default)]
    constraints: Constraints,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Constraints {
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    stepping: Option<f64>,
    #[serde(default, rename = "enum")]
    words: Vec<String>,
}

/// The features of a device, by name.
#[derive(Debug, Clone, Default)]
pub struct Features(BTreeMap<String, Feature>);

/// A command as the API takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub feature: String,
    pub command: &'static str,
    pub body: Json,
}

/// The names of the four programmes for heating, as older devices have them and
/// newer ones, which tell heating and cooling apart.
const COMFORT: [&str; 2] = ["comfortHeating", "comfort"];
const NORMAL: [&str; 2] = ["normalHeating", "normal"];
const REDUCED: [&str; 2] = ["reducedHeating", "reduced"];
const ECO: [&str; 1] = ["eco"];

impl Features {
    /// Those in the answer `data`. One that cannot be read is left out: there
    /// are hundreds, and the others are right.
    pub fn read(data: &[Json]) -> Self {
        let features = data.iter().filter_map(|one| {
            let feature = Feature::deserialize(one).ok()?;
            feature.is_enabled.then(|| (feature.name.clone(), feature))
        });
        Self(features.collect())
    }

    fn property(&self, feature: &str, property: &str) -> Option<&Property> {
        self.0.get(feature)?.properties.get(property)
    }

    pub fn serial(&self) -> Option<String> {
        let serial = self.property("device.serial", "value")?.value.as_str()?;
        Some(one_line(serial))
    }

    /// The number in `property`, in watts if it is a power, and of today or this
    /// year if there is a list.
    fn number(&self, feature: &str, property: &str) -> Option<Reading> {
        let property = self.property(feature, property)?;
        let value = property
            .value
            .as_array()
            .map_or(&property.value, |list| list.first().unwrap_or(&Json::Null));
        let times = match property.unit.as_deref() {
            Some("kilowatt") => 1000.0,
            Some("wattHour") => 0.001,
            _ => 1.0,
        };
        let value = value.as_f64().map(|value| Value::Number(value * times));
        Some(Reading::of(value))
    }

    fn flag(&self, feature: &str, property: &str) -> Option<Reading> {
        let value = &self.property(feature, property)?.value;
        let value = value.as_bool().or_else(|| match value.as_str()? {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        });
        Some(Reading::of(value.map(Value::Yes)))
    }

    fn word(&self, feature: &str, property: &str) -> Option<Reading> {
        let value = &self.property(feature, property)?.value;
        let value = value.as_str().map(|word| Value::Text(one_line(word)));
        Some(Reading::of(value))
    }

    fn command(&self, feature: &str, command: &str) -> Option<&Command> {
        self.0.get(feature)?.commands.get(command)
    }

    fn limits(&self, feature: &str, command: &str, param: &str) -> Option<Limits> {
        let command = self.command(feature, command)?;
        let known = &command.params.get(param)?.constraints;
        let (min, max) = (known.min?, known.max?);
        (min < max).then(|| Limits {
            min,
            max,
            step: known.stepping.filter(|step| *step > 0.0).unwrap_or(1.0),
        })
    }

    /// The feature of the programme of `circuit` that has one of `names`.
    fn program(&self, circuit: u8, names: &[&str]) -> Option<String> {
        let mut known = names.iter().map(|name| program(circuit, name));
        known.find(|name| self.0.contains_key(name))
    }

    /// What the device tells.
    pub fn readings(&self) -> Readings {
        let mut readings = Readings::new();
        self.numbers(&mut readings);
        self.machine(&mut readings);
        for circuit in 0..PARTS {
            self.circuit(circuit, &mut readings);
        }
        // Behind them, because it can depend on how they run.
        self.hot_water(&mut readings);
        readings
    }

    fn numbers(&self, readings: &mut Readings) {
        for (what, feature, property) in NUMBERS {
            if let Some(reading) = self.number(feature, property) {
                // The first one that has a value counts.
                let known = readings.entry(what.of(0)).or_default();
                if known.value.is_none() {
                    *known = reading;
                }
            }
        }
    }

    fn machine(&self, readings: &mut Readings) {
        let mut flag = |point: Point, feature: &str| {
            if let Some(reading) = self.flag(feature, "active") {
                readings.insert(point, reading);
            }
        };
        flag(What::Defrosting.of(0), "heating.outdoor.defrosting");
        flag(What::HotWaterCharging.of(0), "heating.dhw.charging");
        for part in 0..PARTS {
            flag(
                What::Compressor.of(part),
                &format!("heating.compressors.{part}"),
            );
        }
        if let Some(activity) = self.activity() {
            readings.insert(What::Activity.of(0), activity);
        }
        for part in 0..PARTS {
            let statistics = format!("heating.compressors.{part}.statistics");
            let speed = format!("heating.compressors.{part}.sensors.power");
            for (what, feature, property) in [
                (What::CompressorStarts, &statistics, "starts"),
                (What::CompressorHours, &statistics, "hours"),
                (What::CompressorSpeed, &speed, "value"),
            ] {
                if let Some(reading) = self.number(feature, property) {
                    readings.insert(what.of(part), reading);
                }
            }
        }
        if let Some(level) = self.quiet_level() {
            readings.insert(What::QuietLevel.of(0), level);
        }
        if let Some(errors) = self.property("device.messages.errors.raw", "entries") {
            let errors = errors.value.as_array();
            let codes = errors.map(|errors| {
                let codes = errors
                    .iter()
                    .filter_map(|error| error["errorCode"].as_str());
                codes.take(16).map(one_line).collect::<Vec<_>>().join(", ")
            });
            // There are never more than a few, and all are numbers.
            let count = errors.and_then(|errors| u32::try_from(errors.len()).ok());
            let count = count.map(|count| Value::Number(count.into()));
            readings.insert(What::Faults.of(0), Reading::of(count));
            readings.insert(What::FaultCodes.of(0), Reading::of(codes.map(Value::Text)));
        }
    }

    /// What the compressors run for, by their phase, `None` if none of them says
    /// it in a word that is known. Cooling counts more than the rest, as in Home
    /// Assistant.
    fn activity(&self) -> Option<Reading> {
        let phases = (0..PARTS).filter_map(|part| {
            let phase = self.property(&format!("heating.compressors.{part}"), "phase")?;
            let word = phase.value.as_str()?.to_ascii_lowercase();
            Some(match word.replace(['-', ' '], "_").as_str() {
                "cooling" => "cooling",
                "defrost" | "passive_defrost" => "defrosting",
                "heating" => "heating",
                "off" | "pause" | "ready" | "preparing" | "preparing_defrost" => "off",
                _ => return None,
            })
        });
        let phases: Vec<&str> = phases.collect();
        let mut order = ["cooling", "defrosting", "heating", "off"].into_iter();
        let activity = order.find(|activity| phases.contains(activity))?;
        Some(Reading::of(Some(Value::Text(activity.to_owned()))))
    }

    /// How much quieter it is now, `None` if it does not have that.
    fn quiet_level(&self) -> Option<Reading> {
        let levels = ["notReduced", "slightlyReduced", "maxReduced"];
        let levels = levels.iter().zip(QUIET_LEVELS).filter_map(|(name, level)| {
            let feature = format!("heating.noise.reduction.levels.{name}");
            Some((self.flag(&feature, "active")?.value?.yes()?, *level))
        });
        let levels: Vec<_> = levels.collect();
        if levels.is_empty() {
            return None;
        }
        let mut active = levels.iter().filter(|(is_on, _)| *is_on);
        // Two at once make no sense.
        let level = match (active.next(), active.next()) {
            (Some((_, level)), None) => Some(Value::Text((*level).to_owned())),
            _ => None,
        };
        Some(Reading::of(level))
    }

    fn hot_water(&self, readings: &mut Readings) {
        let (main, once) = ("heating.dhw.temperature.main", "heating.dhw.oneTimeCharge");
        if let Some(target) = self.number(main, "value") {
            let limits = self.limits(main, "setTargetTemperature", "temperature");
            let target = Reading {
                takes: limits.map(Takes::Number),
                ..target
            };
            readings.insert(What::HotWaterTarget.of(0), target);
        }
        // `getDomesticHotWaterActive`, and without that `VICARE_TO_HA_HVAC_DHW`.
        let is_on = self.flag("heating.dhw", "status");
        let is_on = is_on.filter(|is_on| is_on.value.is_some());
        let is_on = is_on.unwrap_or_else(|| Reading::of(hot_water_by_mode(readings)));
        readings.insert(What::HotWaterOn.of(0), is_on);
        if let Some(is_on) = self.flag(once, "active") {
            let is_on = Reading {
                takes: self.command(once, "activate").map(|_| Takes::Yes),
                ..is_on
            };
            readings.insert(What::HotWaterOnce.of(0), is_on);
        }
    }

    fn circuit(&self, circuit: u8, readings: &mut Readings) {
        let own = format!("heating.circuits.{circuit}");
        let modes = format!("{own}.operating.modes.active");
        let Some(mode) = self.word(&modes, "value") else {
            return;
        };
        let mut say = |what: What, reading: Reading, takes: Option<Takes>| {
            readings.insert(what.of(circuit), Reading { takes, ..reading });
        };
        let words = self.command(&modes, "setMode");
        let words = words.and_then(|command| command.params.get("mode"));
        let words = words.map(|param| param.constraints.words.clone());
        let words = words.filter(|words| !words.is_empty()).map(Takes::Words);
        say(What::Mode, mode, words);
        if let Some(name) = self.word(&own, "name") {
            say(What::CircuitName, name, None);
        }
        if let Some(program) = self.word(&format!("{own}.operating.programs.active"), "value") {
            let takes = self.programs(circuit).map(Takes::Words);
            say(What::Program, program, takes);
        }
        for (what, names) in [
            (What::ComfortTemperature, COMFORT.as_slice()),
            (What::NormalTemperature, &NORMAL),
            (What::ReducedTemperature, &REDUCED),
            (What::EcoTemperature, &ECO),
        ] {
            let Some(feature) = self.program(circuit, names) else {
                continue;
            };
            if let Some(degrees) = self.number(&feature, "temperature") {
                let limits = self.limits(&feature, "setTemperature", "targetTemperature");
                say(what, degrees, limits.map(Takes::Number));
            }
        }
        for (what, name, property) in [
            (What::RoomTemperature, "sensors.temperature.room", "value"),
            (
                What::CircuitSupplyTemperature,
                "sensors.temperature.supply",
                "value",
            ),
            (What::CurveSlope, "heating.curve", "slope"),
            (What::CurveShift, "heating.curve", "shift"),
        ] {
            if let Some(reading) = self.number(&format!("{own}.{name}"), property) {
                say(what, reading, None);
            }
        }
        if let Some(is_on) = self.flag(&format!("{own}.circulation.pump"), "status") {
            say(What::CircuitPump, is_on, None);
        }
    }

    /// The programmes a person can choose for `circuit`: those that can be
    /// switched on, and the usual two, which come back when they are switched
    /// off.
    fn programs(&self, circuit: u8) -> Option<Vec<String>> {
        let can_be_chosen = |names: &[&str]| {
            let mut names = names.iter();
            let name =
                names.find(|name| self.command(&program(circuit, name), "activate").is_some())?;
            Some((*name).to_owned())
        };
        let chosen: Vec<String> = [COMFORT.as_slice(), &ECO]
            .into_iter()
            .filter_map(can_be_chosen)
            .collect();
        if chosen.is_empty() {
            return None;
        }
        let usual = [NORMAL, REDUCED].into_iter().filter_map(|names| {
            let mut names = names.iter();
            let name = names.find(|name| self.0.contains_key(&program(circuit, name)))?;
            Some((*name).to_owned())
        });
        Some(chosen.into_iter().chain(usual).collect())
    }

    /// The commands that do `write`, one after the other.
    ///
    /// # Errors
    /// The device has no way to it.
    pub fn calls(&self, write: &Write) -> Result<Vec<Call>, NotDone> {
        let circuit = write.point.part;
        let call = |feature: String, command, body| {
            Ok(vec![Call {
                feature,
                command,
                body,
            }])
        };
        let warm = |names: &[&str], degrees: f64| {
            let feature = self.program(circuit, names).ok_or(NotDone::CannotDoThat)?;
            call(
                feature,
                "setTemperature",
                json!({ "targetTemperature": degrees }),
            )
        };
        match (write.point.what, &write.value) {
            (What::Mode, Value::Text(mode)) => {
                let feature = format!("heating.circuits.{circuit}.operating.modes.active");
                call(feature, "setMode", json!({ "mode": mode }))
            }
            (What::Program, Value::Text(wanted)) => self.choose(circuit, wanted),
            (What::ComfortTemperature, Value::Number(degrees)) => warm(&COMFORT, *degrees),
            (What::NormalTemperature, Value::Number(degrees)) => warm(&NORMAL, *degrees),
            (What::ReducedTemperature, Value::Number(degrees)) => warm(&REDUCED, *degrees),
            (What::EcoTemperature, Value::Number(degrees)) => warm(&ECO, *degrees),
            (What::HotWaterTarget, Value::Number(degrees)) => {
                let feature = "heating.dhw.temperature.main".to_owned();
                // A whole number where it is one: the API may take no other.
                let degrees: Json =
                    serde_json::from_str(&plain(*degrees)).unwrap_or_else(|_| json!(degrees));
                call(
                    feature,
                    "setTargetTemperature",
                    json!({ "temperature": degrees }),
                )
            }
            (What::HotWaterOnce, Value::Yes(now)) => {
                let command = if *now { "activate" } else { "deactivate" };
                call("heating.dhw.oneTimeCharge".to_owned(), command, json!({}))
            }
            _ => Err(NotDone::CannotDoThat),
        }
    }

    /// As Home Assistant does it (`ViCareClimate.set_preset_mode`): the
    /// programme that somebody has switched on goes off, and the new one on.
    fn choose(&self, circuit: u8, wanted: &str) -> Result<Vec<Call>, NotDone> {
        let active = format!("heating.circuits.{circuit}.operating.programs.active");
        let active = self.word(&active, "value").and_then(|active| active.value);
        let step = |name: &str, command: &'static str| Call {
            feature: program(circuit, name),
            command,
            body: json!({}),
        };
        let active = active.as_ref().and_then(Value::text);
        let is_on = active.filter(|name| {
            self.command(&program(circuit, name), "deactivate")
                .is_some()
        });
        let mut calls: Vec<Call> = is_on.iter().map(|name| step(name, "deactivate")).collect();
        if self
            .command(&program(circuit, wanted), "activate")
            .is_some()
        {
            calls.push(step(wanted, "activate"));
        }
        if calls.is_empty() {
            let is_day = preset(wanted) == Some("home");
            let (now, then) = if is_day {
                ("night", "day")
            } else {
                ("day", "night")
            };
            return Err(NotDone::Unsuitable(format!(
                "the heating goes from {now} to {then} by the times that are set at the heat pump"
            )));
        }
        Ok(calls)
    }
}

fn program(circuit: u8, name: &str) -> String {
    format!("heating.circuits.{circuit}.operating.programs.{name}")
}

/// The values that stand alone: what each is, its feature and its property. Of
/// two for one value the first that is there counts: newer devices have
/// summaries, and older ones lists that begin with today.
const NUMBERS: &[(What, &str, &str)] = &[
    (
        What::OutsideTemperature,
        "heating.sensors.temperature.outside",
        "value",
    ),
    (
        What::SupplyTemperature,
        "heating.secondaryCircuit.sensors.temperature.supply",
        "value",
    ),
    (
        What::SupplyTemperature,
        "heating.boiler.sensors.temperature.commonSupply",
        "value",
    ),
    (
        What::SupplyTemperature,
        "heating.primaryCircuit.sensors.temperature.supply",
        "value",
    ),
    (
        What::ReturnTemperature,
        "heating.sensors.temperature.return",
        "value",
    ),
    (
        What::ReturnTemperature,
        "heating.secondaryCircuit.sensors.temperature.return",
        "value",
    ),
    (
        What::HotWaterTemperature,
        "heating.dhw.sensors.temperature.dhwCylinder",
        "value",
    ),
    (
        What::HotWaterTemperature,
        "heating.dhw.sensors.temperature.dhwCylinder.top",
        "value",
    ),
    (
        What::PowerTaken,
        "heating.power.consumption.current",
        "value",
    ),
    (What::HeatGiven, "heating.heat.production.current", "value"),
    (
        What::ElectricityHeatingToday,
        "heating.power.consumption.summary.heating",
        "currentDay",
    ),
    (
        What::ElectricityHeatingToday,
        "heating.power.consumption.heating",
        "day",
    ),
    (
        What::ElectricityHeatingYear,
        "heating.power.consumption.summary.heating",
        "currentYear",
    ),
    (
        What::ElectricityHeatingYear,
        "heating.power.consumption.heating",
        "year",
    ),
    (
        What::ElectricityHotWaterToday,
        "heating.power.consumption.summary.dhw",
        "currentDay",
    ),
    (
        What::ElectricityHotWaterToday,
        "heating.power.consumption.dhw",
        "day",
    ),
    (
        What::ElectricityHotWaterYear,
        "heating.power.consumption.summary.dhw",
        "currentYear",
    ),
    (
        What::ElectricityHotWaterYear,
        "heating.power.consumption.dhw",
        "year",
    ),
    (
        What::HeatHeatingToday,
        "heating.heat.production.summary.heating",
        "currentDay",
    ),
    (
        What::HeatHeatingYear,
        "heating.heat.production.summary.heating",
        "currentYear",
    ),
    (
        What::HeatHotWaterToday,
        "heating.heat.production.summary.dhw",
        "currentDay",
    ),
    (
        What::HeatHotWaterYear,
        "heating.heat.production.summary.dhw",
        "currentYear",
    ),
    (What::Cop, "heating.cop.total", "value"),
    (What::CopYear, "heating.spf.total", "value"),
];

/// Whether there is hot water, by how the heating runs: if one of the circuits says
/// so. Of a word that nobody knows it is not known.
fn hot_water_by_mode(readings: &Readings) -> Option<Value> {
    let modes = readings
        .iter()
        .filter(|(point, _)| point.what == What::Mode);
    let is_on = modes.map(|(_, mode)| match mode.value.as_ref()?.text()? {
        "dhw" | "dhwAndHeating" | "dhwAndHeatingCooling" | "forcedNormal" => Some(true),
        "heating" | "forcedReduced" | "standby" => Some(false),
        _ => None,
    });
    let known: Vec<Option<bool>> = is_on.collect();
    if known.contains(&Some(true)) {
        return Some(Value::Yes(true));
    }
    let is_off = !known.is_empty() && known.iter().all(Option::is_some);
    is_off.then_some(Value::Yes(false))
}

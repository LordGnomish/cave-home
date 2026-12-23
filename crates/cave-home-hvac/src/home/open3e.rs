// SPDX-License-Identifier: Apache-2.0
//! The ready table for a Vitocal that `Open3E` reads.
//!
//! `Open3E` (<https://github.com/open3e/open3e>, Apache-2.0) reads the devices of
//! Viessmann's E3 generation over the bus inside them and speaks MQTT. The
//! topics, the messages and the numbers and names of the data points are those
//! of its `README.md`, `Open3Eclient.py`, `Open3Edatapoints.py` and
//! `Open3Eenums.py`, read on 2026-12-23 (commit `98b9da6`).
//!
//! Which of them a device has is another question. The adapter asks for each
//! one by itself, and one without an answer is not in the home.

use super::point::What;
use super::table::{Ask, CommandTo, Entry, Healthy, Online, Table, UNUSED, VALUE};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// How `Open3E` has been started.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Open3e {
    /// What tells this heat pump from another one, for ever.
    pub id: String,
    /// What the household calls it.
    pub name: String,
    pub model: Option<String>,
    /// The name of the topic after `-m`.
    pub topic: String,
    /// The topic after `-l`.
    pub commands: String,
    /// The text after `-mfstr`, if there is one.
    pub names: String,
    /// The address of the heat pump, and the name it has in `devices.json`.
    pub address: u16,
    pub device: Option<String>,
}

impl Default for Open3e {
    fn default() -> Self {
        Self {
            id: "open3e".to_owned(),
            name: "Heat pump".to_owned(),
            model: None,
            topic: "open3e".to_owned(),
            commands: "open3e/cmnd".to_owned(),
            names: "{didName}".to_owned(),
            address: 0x680,
            device: None,
        }
    }
}

/// How many seconds a value may be old: what changes all the time, and what is
/// counted.
const SOON: u32 = 60;
const LATER: u32 = 600;

const CIRCUITS: [&str; 4] = ["One", "Two", "Three", "Four"];

type Words = &'static [(&'static str, &'static str)];

/// Which field of a data point is which value: the value, the number and the
/// name of the data point, the field, what its words mean, and how old it may
/// be.
type Row = (What, u16, &'static str, Option<&'static str>, Words, u32);

/// One of them, for the whole heat pump or for one of its circuits.
struct Of {
    what: What,
    part: u8,
    did: u16,
    name: String,
    field: Option<&'static str>,
    words: Words,
    every: u32,
}

/// `Mode` of a circuit (`OpModes`).
const MODES: &[(&str, &str)] = &[
    ("Off", "standby"),
    ("Heating", "heating"),
    ("Parallel Operation: Heating HotWater", "dhwAndHeating"),
    ("Parallel Operation: Heating Cooling", "heatingCooling"),
    ("Cooling", "cooling"),
    ("Automatic", "auto"),
];

/// Those of them a person can choose.
const CHOICES: [(&str, &str); 4] = [
    ("standby", "Off"),
    ("heating", "Heating"),
    ("heatingCooling", "Parallel Operation: Heating Cooling"),
    ("cooling", "Cooling"),
];

/// `State` of a circuit (`OpStates`).
const PROGRAMS: &[(&str, &str)] = &[
    ("Off", "standby"),
    ("Heating Reduced", "reduced"),
    ("Heating Normal", "normal"),
    ("Heating Comfort", "comfort"),
    ("Fixed Flow Temperature", "fixed"),
    ("Frost Protection", "frostprotection"),
    ("Energy Saving Reduced", "reducedEnergySaving"),
    ("Energy Saving Normal", "normalEnergySaving"),
    ("Energy Saving Comfort", "comfortEnergySaving"),
    ("Cooling Reduced", "reducedCooling"),
    ("Cooling Normal", "normalCooling"),
    ("Cooling Comfort", "comfortCooling"),
    // A circuit that the device could have and the house does not.
    ("No request", UNUSED),
];

/// `State` of the refrigerant circuit (`RefrigerationCircuitOperationModes`).
const ACTIVITIES: &[(&str, &str)] = &[
    ("Off", "off"),
    ("ShutDown", "off"),
    ("Heating", "heating"),
    ("Cooling", "cooling"),
    ("De-icing", "defrosting"),
    ("Grid-lock", "blocked"),
];

const LEVELS: &[(&str, &str)] = &[("0", "off"), ("1", "slightly"), ("2", "most")];
const GRID: &[(&str, &str)] = &[
    ("1", "blocked"),
    ("2", "normal"),
    ("3", "recommended"),
    ("4", "forced"),
];
const ONCE: &[(&str, &str)] = &[("0", "off"), ("2", "on")];
const ON_OFF: &[(&str, &str)] = &[("On", "on"), ("Off", "off")];
/// The pump of the refrigerant circuit runs, or it is about to stop.
const CHARGING: &[(&str, &str)] = &[("Idle", "off"), ("Active", "on"), ("Postrun", "on")];
const DEFROSTING: &[(&str, &str)] = &[
    ("Off", "off"),
    ("ShutDown", "off"),
    ("Heating", "off"),
    ("Cooling", "off"),
    ("Manual", "off"),
    ("De-icing", "on"),
    ("Grid-lock", "off"),
];

const NONE: Words = &[];
const ACTUAL: Option<&str> = Some("Actual");
const TODAY: Option<&str> = Some("Today");
const YEAR: Option<&str> = Some("CurrentYear");
const STATE: Option<&str> = Some("State.Text");

const QUIET: &str = "NoiseReductionSettings";
const REFRIGERANT: &str = "RefrigerationCircuitOperationMode";
const STATISTICS: &str = "HeatPumpCompressorStatistical";
const ROOMS_TAKE: &str = "EnergyConsumptionCentralHeating";
const WATER_TAKES: &str = "EnergyConsumptionDomesticHotWater";
const ROOMS_GET: &str = "GeneratedCentralHeatingOutput";
const WATER_GETS: &str = "GeneratedDomesticHotWaterOutput";
const RATIO: &str = "SeasonalCoefficientOfPerformanceHeatingAndDomesticHotWater";

const WHOLE: &[Row] = &[
    (
        What::SupplyTemperature,
        268,
        "FlowTemperatureSensor",
        ACTUAL,
        NONE,
        SOON,
    ),
    (
        What::ReturnTemperature,
        269,
        "ReturnTemperatureSensor",
        ACTUAL,
        NONE,
        SOON,
    ),
    (
        What::HotWaterTemperature,
        271,
        "DomesticHotWaterSensor",
        ACTUAL,
        NONE,
        SOON,
    ),
    (
        What::OutsideTemperature,
        274,
        "OutsideTemperatureSensor",
        ACTUAL,
        NONE,
        SOON,
    ),
    (
        What::HotWaterTarget,
        396,
        "DomesticHotWaterTemperatureSetpoint",
        None,
        NONE,
        SOON,
    ),
    (
        What::HotWaterCharging,
        2320,
        "DomesticHotWaterStatus",
        Some("Text"),
        CHARGING,
        SOON,
    ),
    (
        What::HotWaterOnce,
        1007,
        "CurrentQuickMode",
        Some("OpMode"),
        ONCE,
        SOON,
    ),
    (What::Activity, 2806, REFRIGERANT, STATE, ACTIVITIES, SOON),
    (What::Defrosting, 2806, REFRIGERANT, STATE, DEFROSTING, SOON),
    (
        What::PowerTaken,
        2488,
        "CurrentElectricalPowerConsumptionSystem",
        None,
        NONE,
        SOON,
    ),
    (
        What::HeatGiven,
        2496,
        "CurrentThermalCapacitySystem",
        None,
        NONE,
        SOON,
    ),
    (
        What::Compressor,
        2351,
        "HeatPumpCompressor",
        Some("PowerState.Text"),
        ON_OFF,
        SOON,
    ),
    (
        What::CompressorSpeed,
        2346,
        "CompressorSpeedPercent",
        None,
        NONE,
        SOON,
    ),
    (
        What::CompressorStarts,
        2369,
        STATISTICS,
        Some("starts"),
        NONE,
        LATER,
    ),
    (
        What::CompressorHours,
        2369,
        STATISTICS,
        Some("hours"),
        NONE,
        LATER,
    ),
    (
        What::ElectricityHeatingToday,
        548,
        ROOMS_TAKE,
        TODAY,
        NONE,
        LATER,
    ),
    (
        What::ElectricityHeatingYear,
        548,
        ROOMS_TAKE,
        YEAR,
        NONE,
        LATER,
    ),
    (
        What::ElectricityHotWaterToday,
        565,
        WATER_TAKES,
        TODAY,
        NONE,
        LATER,
    ),
    (
        What::ElectricityHotWaterYear,
        565,
        WATER_TAKES,
        YEAR,
        NONE,
        LATER,
    ),
    (What::HeatHeatingToday, 1211, ROOMS_GET, TODAY, NONE, LATER),
    (What::HeatHeatingYear, 1211, ROOMS_GET, YEAR, NONE, LATER),
    (
        What::HeatHotWaterToday,
        1391,
        WATER_GETS,
        TODAY,
        NONE,
        LATER,
    ),
    (What::HeatHotWaterYear, 1391, WATER_GETS, YEAR, NONE, LATER),
    (What::CopYear, 2625, RATIO, YEAR, NONE, LATER),
    (What::Faults, 265, "ErrorDtcList", Some("Count"), NONE, SOON),
    (
        What::FaultCodes,
        265,
        "ErrorDtcList",
        Some("ListEntries.*.Error.Text"),
        NONE,
        SOON,
    ),
    (What::Quiet, 2540, QUIET, Some("Enabled"), NONE, SOON),
    (What::QuietLevel, 2540, QUIET, Some("Level"), LEVELS, SOON),
    (
        What::SmartGrid,
        543,
        "SmartGridReadyConsolidator",
        Some("OperatingStatus"),
        GRID,
        SOON,
    ),
];

/// Those of the first circuit, with the name behind `MixerOneCircuit`. The
/// last number says how far on the same one of the next circuit is.
const CIRCUIT: &[(Row, u16)] = &[
    (
        (
            What::Mode,
            1415,
            "OperationState",
            Some("Mode.Text"),
            MODES,
            SOON,
        ),
        1,
    ),
    (
        (What::Program, 1415, "OperationState", STATE, PROGRAMS, SOON),
        1,
    ),
    (
        (
            What::ComfortTemperature,
            424,
            SETPOINT,
            Some("Comfort"),
            NONE,
            SOON,
        ),
        2,
    ),
    (
        (
            What::NormalTemperature,
            424,
            SETPOINT,
            Some("Standard"),
            NONE,
            SOON,
        ),
        2,
    ),
    (
        (
            What::ReducedTemperature,
            424,
            SETPOINT,
            Some("Reduced"),
            NONE,
            SOON,
        ),
        2,
    ),
    (
        (
            What::RoomTemperature,
            334,
            "RoomTemperatureSensor",
            ACTUAL,
            NONE,
            SOON,
        ),
        1,
    ),
    (
        (
            What::CircuitSupplyTemperature,
            284,
            "FlowTemperatureSensor",
            ACTUAL,
            NONE,
            SOON,
        ),
        2,
    ),
    (
        (
            What::CurveSlope,
            880,
            "CentralHeatingCurve",
            Some("Gradient"),
            NONE,
            SOON,
        ),
        1,
    ),
    (
        (
            What::CurveShift,
            880,
            "CentralHeatingCurve",
            Some("Level"),
            NONE,
            SOON,
        ),
        1,
    ),
];
const SETPOINT: &str = "RoomTemperatureSetpoint";

fn points() -> Vec<Of> {
    let of = |row: &Row, part: u8, did: u16, name: String| Of {
        what: row.0,
        part,
        did,
        name,
        field: row.3,
        words: row.4,
        every: row.5,
    };
    let whole = WHOLE.iter().map(|row| of(row, 0, row.1, row.2.to_owned()));
    let circuits = (0_u8..).zip(CIRCUITS).flat_map(|(part, number)| {
        CIRCUIT.iter().map(move |(row, step)| {
            let name = format!("Mixer{number}Circuit{}", row.2);
            of(row, part, row.1 + u16::from(part) * step, name)
        })
    });
    whole.chain(circuits).collect()
}

/// A room is not to be colder than Home Assistant lets it be
/// (`VICARE_TEMP_HEATING_MIN`), nor warmer than a room is. The second number is
/// a decision of this adapter: the device has a limit of its own.
const ROOM: (f64, f64, f64) = (3.0, 30.0, 0.5);
/// `VICARE_TEMP_WATER_MIN` and `VICARE_TEMP_WATER_MAX` of Home Assistant.
const WATER: (f64, f64, f64) = (10.0, 60.0, 1.0);

impl Open3e {
    /// The table for the heat pump.
    #[must_use]
    pub fn table(&self) -> Table {
        Table {
            id: self.id.clone(),
            name: self.name.clone(),
            maker: Some("Viessmann".to_owned()),
            model: self.model.clone(),
            online: Some(Online {
                topic: format!("{}/LWT", self.topic),
                yes: "online".to_owned(),
            }),
            trouble: Some(format!("{}/ERR", self.topic)),
            silence_minutes: 15,
            values: points().iter().map(|of| self.entry(of)).collect(),
        }
    }

    fn entry(&self, of: &Of) -> Entry {
        let words = of.words.iter();
        let words = words.map(|(theirs, ours)| ((*theirs).to_owned(), (*ours).to_owned()));
        Entry {
            value: of.what,
            part: of.part,
            topic: format!("{}/{}", self.topic, self.name_of(of)),
            field: of.field.map(str::to_owned),
            words: words.collect(),
            times: 1.0,
            healthy: healthy(&of.name),
            ask: Some(Ask {
                topic: self.commands.clone(),
                payload: self.request("read", &json!([of.did])),
                every: of.every,
            }),
            command: self.command(of),
        }
    }

    fn request(&self, mode: &str, data: &Json) -> String {
        let mut request = json!({ "mode": mode, "data": data });
        if self.address != Self::default().address {
            request["addr"] = json!(format!("{:#05x}", self.address));
        }
        request.to_string()
    }

    /// The name of the topic, as the text after `-mfstr` has it: `{didName}`,
    /// `{didNumber:04d}`, `{ecuAddr:03X}`, `{device}`.
    fn name_of(&self, of: &Of) -> String {
        let device = self.device.clone();
        let device = device.unwrap_or_else(|| format!("{:#05x}", self.address));
        let mut name = String::new();
        let mut rest = self.names.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            name.push_str(before);
            let Some((field, after)) = after.split_once('}') else {
                rest = after;
                break;
            };
            let (field, form) = field.split_once(':').unwrap_or((field, ""));
            match field {
                "didName" => name.push_str(&of.name),
                "device" => name.push_str(&device),
                "didNumber" => name.push_str(&formatted(of.did, form)),
                "ecuAddr" => name.push_str(&formatted(self.address, form)),
                _ => {}
            }
            rest = after;
        }
        name.push_str(rest);
        name
    }

    fn command(&self, of: &Of) -> Option<CommandTo> {
        let far = u16::from(of.part);
        let rooms = |field: &str| {
            let place = json!(format!("{}.{field}", 424 + 2 * far));
            (place, ROOM)
        };
        let (place, (min, max, step)) = match of.what {
            What::HotWaterTarget => (json!(396), WATER),
            What::ComfortTemperature => rooms("Comfort"),
            What::NormalTemperature => rooms("Standard"),
            What::ReducedTemperature => rooms("Reduced"),
            What::Mode => {
                let place = format!("{}.Mode", 1415 + far);
                return Some(
                    self.words(
                        CHOICES
                            .iter()
                            .map(|(ours, theirs)| (*ours, json!([[place.as_str(), theirs]]))),
                    ),
                );
            }
            What::HotWaterOnce => {
                let wish = |mode: u8, required: &str| json!([[1006, { "OpMode": mode, "Required": required, "Unknown": "0000" }]]);
                return Some(
                    self.words([("on", wish(2, "on")), ("off", wish(0, "off"))].into_iter()),
                );
            }
            What::Quiet => {
                let wish = |on: u8| json!([["2540.Enabled", on]]);
                return Some(self.words([("on", wish(1)), ("off", wish(0))].into_iter()));
            }
            _ => return None,
        };
        // The number goes in where the text has the word for it.
        let quoted = json!(VALUE).to_string();
        let payload = self.request("write", &json!([[place, VALUE]]));
        Some(CommandTo {
            topic: self.commands.clone(),
            payload: payload.replace(&quoted, VALUE),
            payloads: BTreeMap::new(),
            min: Some(min),
            max: Some(max),
            step,
        })
    }

    fn words<'a>(&self, wishes: impl Iterator<Item = (&'a str, Json)>) -> CommandTo {
        CommandTo {
            topic: self.commands.clone(),
            payload: String::new(),
            payloads: wishes
                .map(|(word, data)| (word.to_owned(), self.request("write", &data)))
                .collect(),
            min: None,
            max: None,
            step: 1.0,
        }
    }
}

/// How the sensor with this data point says that it is all right. Those in the
/// rooms have a number for it, and the others a word (`SensorStates`).
fn healthy(name: &str) -> Option<Healthy> {
    let (field, says) = if name.ends_with("RoomTemperatureSensor") {
        ("Error", "0")
    } else if name.ends_with("TemperatureSensor") || name == "DomesticHotWaterSensor" {
        ("SensorStatus.Text", "no_error")
    } else {
        return None;
    };
    Some(Healthy {
        field: field.to_owned(),
        says: says.to_owned(),
    })
}

/// `number` as Python writes it for `form`: `04d`, `03X`, or nothing.
fn formatted(number: u16, form: &str) -> String {
    let kind = form.chars().last().filter(char::is_ascii_alphabetic);
    let width = kind.map_or(form, |kind| form.trim_end_matches(kind));
    let is_filled = width.starts_with('0');
    let width: usize = width.parse().unwrap_or(0).min(16);
    let digits = match kind {
        Some('x') => format!("{number:x}"),
        Some('X') => format!("{number:X}"),
        _ => number.to_string(),
    };
    if is_filled {
        format!("{digits:0>width$}")
    } else {
        format!("{digits:>width$}")
    }
}

#[cfg(test)]
mod tests {
    use super::{Open3e, What, formatted};

    /// The one the documentation of the option has.
    const LONG: &str = concat!(
        "{ecuAddr:03X}_",
        "{device}_",
        "{didNumber:04d}_",
        "{didName}"
    );

    #[test]
    fn a_topic_has_the_name_that_open3e_gives_it() {
        let topic = |names: &str| {
            let table = Open3e {
                names: names.to_owned(),
                ..Open3e::default()
            }
            .table();
            let supply = table.values.into_iter().next();
            supply.map(|entry| entry.topic)
        };
        for (names, expected) in [
            ("{didName}", "open3e/FlowTemperatureSensor"),
            ("{didNumber}_{didName}", "open3e/268_FlowTemperatureSensor"),
            (LONG, "open3e/680_0x680_0268_FlowTemperatureSensor"),
        ] {
            assert_eq!(topic(names).as_deref(), Some(expected));
        }
        assert_eq!(formatted(7, "4d"), "   7");
    }

    #[test]
    fn another_device_on_the_bus_is_named_in_every_message() {
        let table = Open3e {
            address: 0x6a1,
            ..Open3e::default()
        }
        .table();
        for entry in &table.values {
            let asks = entry.ask.iter().map(|ask| &ask.payload);
            let command = entry.command.iter();
            let commands = command.flat_map(|command| {
                let single = Some(&command.payload).filter(|payload| !payload.is_empty());
                command.payloads.values().chain(single)
            });
            for payload in asks.chain(commands) {
                assert!(payload.contains(r#""addr":"0x6a1""#), "{payload}");
            }
        }
    }

    #[test]
    fn the_table_is_one_that_can_be_used() {
        let table = Open3e::default().table();
        assert_eq!(table.check(), Ok(()));
        let has = |what: What| table.values.iter().any(|entry| entry.value == what);
        assert!(has(What::HotWaterTarget) && has(What::CopYear));
    }
}

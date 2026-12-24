// SPDX-License-Identifier: Apache-2.0
//! What a device says, as things to show in the home.
//!
//! Classes, units and most names are those that Home Assistant gives to the
//! inverters, meters and batteries of its Fronius integration
//! (`components/fronius/{sensor.py,strings.json}`).

use super::chain::Flows;
use crate::battery::{BatteryReading, ChargeState};
use crate::strings::StringReading;
use crate::{InverterReading, MeterReading, OperatingState};
use cave_home_energy::{Kind, Lang, Name, Thing, number, on_off};
use cave_home_hub::Attributes;
use serde_json::json;

/// What an inverter can be doing.
const STATES: &[&str] = &[
    "off",
    "sleeping",
    "starting",
    "running",
    "throttled",
    "shutting_down",
    "fault",
    "standby",
];

/// What a battery can be doing.
const CHARGE_STATES: &[&str] = &[
    "off",
    "empty",
    "discharging",
    "charging",
    "full",
    "holding",
    "testing",
];

/// To what a thing belongs. An inverter sleeps at night, a meter does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Inverter,
    Meter,
    Battery,
}

/// Something to show, and how it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub part: Part,
    pub thing: Thing,
    pub state: Option<String>,
    pub more: Attributes,
}

/// Puts the things of one device together.
pub struct Things {
    /// What tells the device from all others.
    key: String,
    language: Lang,
    pub shown: Vec<Shown>,
    /// Whether an inverter among them says that it does nothing: that is how a
    /// day ends.
    pub has_nothing_to_do: bool,
    /// Whether the device has said all of it, and refused nothing.
    pub is_whole: bool,
    /// The beginnings of the ids of strings that are none, but its battery.
    pub no_strings: Vec<String>,
}

impl Things {
    pub const fn new(key: String, language: Lang) -> Self {
        Self {
            key,
            language,
            shown: Vec::new(),
            has_nothing_to_do: false,
            is_whole: true,
            no_strings: Vec::new(),
        }
    }

    /// A total of 0 is none, whatever the model: the device has not read it.
    fn put(&mut self, part: Part, id: &str, kind: Kind, name: &str, state: Option<String>) {
        let state = state.filter(|state| kind != Kind::Energy || state != "0");
        self.shown.push(Shown {
            part,
            thing: Thing {
                unique_id: format!("{}_{id}", self.key),
                kind,
                name: name.to_owned(),
            },
            state,
            more: Attributes::new(),
        });
    }

    fn value(&mut self, part: Part, id: &str, kind: Kind, name: Name, value: Option<f64>) {
        let name = name.text(self.language);
        self.put(part, id, kind, name, value.and_then(number));
    }

    pub fn inverter(&mut self, says: &InverterReading, events: &[&str]) {
        use Part::Inverter as Of;
        for (id, kind, name, value) in [
            ("power", Kind::Power, AC_POWER, says.ac_power_w),
            ("current", Kind::Current, AC_CURRENT, says.ac_current_a),
            ("voltage", Kind::Voltage, AC_VOLTAGE, says.ac_voltage_v),
            ("frequency", Kind::Frequency, FREQUENCY, says.frequency_hz),
            ("dc_power", Kind::Power, DC_POWER, says.dc_power_w),
            (
                "energy",
                Kind::Energy,
                TOTAL_ENERGY,
                says.lifetime_energy_kwh(),
            ),
            (
                "temperature",
                Kind::Temperature,
                TEMPERATURE,
                says.temperature_c,
            ),
        ] {
            self.value(Of, id, kind, name, value);
        }
        let is_idle = matches!(
            says.state,
            OperatingState::Off
                | OperatingState::Sleeping
                | OperatingState::ShuttingDown
                | OperatingState::Standby
        );
        self.has_nothing_to_do = is_idle || says.ac_power_w.is_some_and(|power| power <= 0.0);
        let state = state_word(says.state).map(str::to_owned);
        let name = STATUS.text(self.language);
        self.put(Of, "status", Kind::Word(STATES), name, state);
        let has_problem = says.state.is_fault() || !events.is_empty();
        let name = PROBLEM.text(self.language);
        let state = Some(on_off(has_problem));
        self.put(Of, "problem", Kind::Problem, name, state);
        if let Some(problem) = self.shown.last_mut() {
            let events = ("problems".to_owned(), json!(events));
            problem.more = Attributes::from([events]);
        }
    }

    pub fn strings(&mut self, strings: &[StringReading]) {
        for (string, count) in strings.iter().zip(1..) {
            let number = format!("{count}");
            let called = if string.name.is_empty() {
                &number
            } else {
                &string.name
            };
            for (id, kind, name, value) in [
                ("power", Kind::Power, POWER, string.power_w),
                (
                    "energy",
                    Kind::Energy,
                    ENERGY,
                    string.energy_wh.map(|energy| energy / 1000.0),
                ),
                ("voltage", Kind::Voltage, VOLTAGE, string.voltage_v),
                ("current", Kind::Current, CURRENT, string.current_a),
            ] {
                let (word, name) = (STRING.text(self.language), name.text(self.language));
                let name = format!("{word} {called} {name}");
                let id = format!("string_{count}_{id}");
                let value = value.and_then(cave_home_energy::number);
                self.put(Part::Inverter, &id, kind, &name, value);
            }
        }
    }

    pub fn meter(&mut self, says: &MeterReading) {
        let to_kwh = |energy: Option<f64>| energy.map(|energy| energy / 1000.0);
        for (id, kind, name, value) in [
            (
                "meter_power",
                Kind::Power,
                METER_POWER,
                says.total_real_power_w,
            ),
            (
                "meter_consumed",
                Kind::Energy,
                CONSUMED,
                to_kwh(says.total_energy_imported_wh),
            ),
            (
                "meter_produced",
                Kind::Energy,
                PRODUCED,
                to_kwh(says.total_energy_exported_wh),
            ),
        ] {
            self.value(Part::Meter, id, kind, name, value);
        }
    }

    /// What went into the battery and came out of it.
    /// `count` strings are in front of these two.
    pub fn flows(&mut self, flows: &Flows, count: usize) {
        let key = &self.key;
        let none = [count + 1, count + 2].map(|number| format!("{key}_string_{number}_"));
        self.no_strings = none.to_vec();
        for (id, name, flow) in [
            ("battery_energy", BATTERY_GIVEN, &flows.given),
            ("battery_return_energy", BATTERY_TAKEN, &flows.taken),
        ] {
            let energy = flow.energy_wh.map(|energy| energy / 1000.0);
            self.value(Part::Battery, id, Kind::Energy, name, energy);
        }
    }

    pub fn battery(&mut self, says: &BatteryReading) {
        use Part::Battery as Of;
        self.value(
            Of,
            "battery_charge",
            Kind::Charge,
            CHARGE,
            says.charge_percent,
        );
        self.value(
            Of,
            "battery_power",
            Kind::Power,
            BATTERY_POWER,
            says.power_w,
        );
        let state = says.state.map(charge_word).map(str::to_owned);
        let name = BATTERY_STATUS.text(self.language);
        self.put(Of, "battery_status", Kind::Word(CHARGE_STATES), name, state);
        let name = BATTERY_PROBLEM.text(self.language);
        let state = says.has_fault.map(on_off);
        self.put(Of, "battery_problem", Kind::Problem, name, state);
    }
}

impl Shown {
    /// How this is while the inverter sleeps and says nothing: it gives
    /// nothing, and has counted what it had counted before. `None` if nobody
    /// knows, because this does not sleep. What it has never said is not known
    /// at night either.
    pub fn asleep(&self) -> Option<Self> {
        if self.part != Part::Inverter {
            return None;
        }
        let state = match self.thing.kind {
            Kind::Power | Kind::Current => self.state.as_ref().map(|_| "0".to_owned()),
            Kind::Word(_) => Some("sleeping".to_owned()),
            Kind::Energy | Kind::Problem => self.state.clone(),
            _ => None,
        };
        Some(Self {
            state,
            ..self.clone()
        })
    }
}

const fn state_word(state: OperatingState) -> Option<&'static str> {
    Some(match state {
        OperatingState::Off => STATES[0],
        OperatingState::Sleeping => STATES[1],
        OperatingState::Starting => STATES[2],
        OperatingState::Mppt => STATES[3],
        OperatingState::Throttled => STATES[4],
        OperatingState::ShuttingDown => STATES[5],
        OperatingState::Fault => STATES[6],
        OperatingState::Standby => STATES[7],
        OperatingState::Other(_) => return None,
    })
}

const fn charge_word(state: ChargeState) -> &'static str {
    match state {
        ChargeState::Off => CHARGE_STATES[0],
        ChargeState::Empty => CHARGE_STATES[1],
        ChargeState::Discharging => CHARGE_STATES[2],
        ChargeState::Charging => CHARGE_STATES[3],
        ChargeState::Full => CHARGE_STATES[4],
        ChargeState::Holding => CHARGE_STATES[5],
        ChargeState::Testing => CHARGE_STATES[6],
    }
}

const AC_POWER: Name = Name::new("AC power", "Leistung", "Güç");
const AC_CURRENT: Name = Name::new("AC current", "Strom", "Akım");
const AC_VOLTAGE: Name = Name::new("AC voltage", "Spannung", "Gerilim");
const FREQUENCY: Name = Name::new("Frequency", "Frequenz", "Frekans");
const DC_POWER: Name = Name::new("DC power", "Leistung der Module", "Panellerin gücü");
const TOTAL_ENERGY: Name = Name::new("Total energy", "Energie gesamt", "Toplam enerji");
const TEMPERATURE: Name = Name::new("Temperature", "Temperatur", "Sıcaklık");
const STATUS: Name = Name::new("Status", "Status", "Durum");
const PROBLEM: Name = Name::new("Problem", "Problem", "Sorun");
const STRING: Name = Name::new("String", "Strang", "Dizi");
const POWER: Name = Name::new("power", "Leistung", "gücü");
const ENERGY: Name = Name::new("energy", "Energie", "enerjisi");
const VOLTAGE: Name = Name::new("voltage", "Spannung", "gerilimi");
const CURRENT: Name = Name::new("current", "Strom", "akımı");
const METER_POWER: Name = Name::new("Power", "Leistung", "Güç");
const CONSUMED: Name = Name::new("Energy consumed", "Energie bezogen", "Alınan enerji");
const PRODUCED: Name = Name::new("Energy produced", "Energie eingespeist", "Verilen enerji");
const CHARGE: Name = Name::new("State of charge", "Ladestand", "Doluluk");
const BATTERY_POWER: Name = Name::new("Battery power", "Batterieleistung", "Batarya gücü");
const BATTERY_GIVEN: Name = Name::new(
    "Battery discharging energy total",
    "Energie aus der Batterie gesamt",
    "Bataryadan alınan toplam enerji",
);
const BATTERY_TAKEN: Name = Name::new(
    "Battery charging energy total",
    "Energie in die Batterie gesamt",
    "Bataryaya giden toplam enerji",
);
const BATTERY_STATUS: Name = Name::new("Battery status", "Batteriestatus", "Batarya durumu");
const BATTERY_PROBLEM: Name = Name::new("Battery problem", "Batterieproblem", "Batarya sorunu");

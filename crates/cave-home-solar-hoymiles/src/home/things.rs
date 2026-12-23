// SPDX-License-Identifier: Apache-2.0
//! What an inverter and its panels say, as things to show in the home.

use super::message::{Inverter, Panel, Yields};
use cave_home_energy::{Kind, Lang, Name, Thing, number, on_off};
use cave_home_hub::Attributes;
use serde_json::json;

/// What the unique id of a thing ends with that can be set.
pub const LIMIT_ID: &str = "limit";
/// The same for the one that is there whether the inverter answers or not.
pub const REACHABLE_ID: &str = "reachable";

/// Something to show, and how it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub thing: Thing,
    pub state: Option<String>,
    pub more: Attributes,
}

impl Shown {
    fn new(serial: &str, id: &str, kind: Kind, name: String, value: Option<f64>) -> Self {
        Self {
            thing: Thing {
                unique_id: format!("{serial}_{id}"),
                kind,
                name,
            },
            state: value.and_then(number),
            more: Attributes::new(),
        }
    }

    /// How this is while the inverter sleeps: it gives nothing, and has made
    /// what it had made before. What it has never said is not known at night
    /// either.
    pub fn asleep(&self) -> Self {
        let state = match self.thing.kind {
            Kind::Power | Kind::Current => self.state.as_ref().map(|_| "0".to_owned()),
            Kind::Energy | Kind::Setting => self.state.clone(),
            _ => None,
        };
        Self {
            state,
            ..self.clone()
        }
    }
}

/// Whether the inverter can be reached.
pub fn reachable(inverter: &Inverter, language: Lang) -> Shown {
    let name = REACHABLE.text(language).to_owned();
    Shown {
        state: Some(on_off(inverter.is_reachable)),
        ..Shown::new(&inverter.serial, REACHABLE_ID, Kind::Reachable, name, None)
    }
}

/// What the inverter measures, and its limit if that `can_be_set`.
pub fn things(inverter: &Inverter, can_be_set: bool, language: Lang) -> Vec<Shown> {
    let serial = &inverter.serial;
    let says = inverter.measures.clone().unwrap_or_default();
    let Yields { day, total } = says.yields;
    let mut shown: Vec<Shown> = [
        ("power", Kind::Power, AC_POWER, says.power),
        ("voltage", Kind::Voltage, AC_VOLTAGE, says.voltage),
        ("current", Kind::Current, AC_CURRENT, says.current),
        ("frequency", Kind::Frequency, FREQUENCY, says.frequency),
        ("dc_power", Kind::Power, DC_POWER, says.dc_power),
        ("energy_today", Kind::Energy, ENERGY_TODAY, day),
        ("energy", Kind::Energy, TOTAL_ENERGY, total),
        (
            "temperature",
            Kind::Temperature,
            TEMPERATURE,
            says.temperature,
        ),
        ("efficiency", Kind::Share, EFFICIENCY, says.efficiency),
    ]
    .into_iter()
    .map(|(id, kind, name, value)| {
        Shown::new(serial, id, kind, name.text(language).to_owned(), value)
    })
    .collect();
    for (panel, count) in says.panels.iter().zip(1..) {
        shown.extend(panel_things(serial, panel, count, language));
    }
    if can_be_set {
        let name = LIMIT.text(language).to_owned();
        let mut limit = Shown::new(serial, LIMIT_ID, Kind::Setting, name, inverter.limit);
        let more = [
            ("min", json!(0)),
            ("max", json!(100)),
            ("step", json!(1)),
            ("mode", json!("auto")),
            ("unit_of_measurement", json!("%")),
        ];
        limit.more = more
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        shown.push(limit);
    }
    shown
}

fn panel_things(
    serial: &str,
    panel: &Panel,
    count: usize,
    language: Lang,
) -> impl Iterator<Item = Shown> + use<> {
    let Yields { day, total } = panel.yields;
    let called = panel.name.clone();
    let called = called.unwrap_or_else(|| format!("{} {count}", PANEL.text(language)));
    let serial = serial.to_owned();
    [
        ("power", Kind::Power, POWER, panel.power),
        ("voltage", Kind::Voltage, VOLTAGE, panel.voltage),
        ("current", Kind::Current, CURRENT, panel.current),
        ("energy_today", Kind::Energy, PANEL_TODAY, day),
        ("energy", Kind::Energy, PANEL_TOTAL, total),
    ]
    .into_iter()
    .map(move |(id, kind, name, value)| {
        let id = format!("panel_{count}_{id}");
        let name = format!("{called} {}", name.text(language));
        Shown::new(&serial, &id, kind, name, value)
    })
}

const AC_POWER: Name = Name::new("AC power", "Leistung", "Güç");
const AC_VOLTAGE: Name = Name::new("AC voltage", "Spannung", "Gerilim");
const AC_CURRENT: Name = Name::new("AC current", "Strom", "Akım");
const FREQUENCY: Name = Name::new("Frequency", "Frequenz", "Frekans");
const DC_POWER: Name = Name::new("DC power", "Leistung der Module", "Panellerin gücü");
const ENERGY_TODAY: Name = Name::new("Energy today", "Energie heute", "Bugünkü enerji");
const TOTAL_ENERGY: Name = Name::new("Total energy", "Energie gesamt", "Toplam enerji");
const TEMPERATURE: Name = Name::new("Temperature", "Temperatur", "Sıcaklık");
const EFFICIENCY: Name = Name::new("Efficiency", "Wirkungsgrad", "Verim");
const REACHABLE: Name = Name::new("Reachable", "Erreichbar", "Ulaşılabilir");
const LIMIT: Name = Name::new("Power limit", "Leistungsgrenze", "Güç sınırı");
const PANEL: Name = Name::new("Panel", "Modul", "Panel");
const POWER: Name = Name::new("power", "Leistung", "gücü");
const VOLTAGE: Name = Name::new("voltage", "Spannung", "gerilimi");
const CURRENT: Name = Name::new("current", "Strom", "akımı");
const PANEL_TODAY: Name = Name::new("energy today", "Energie heute", "bugünkü enerjisi");
const PANEL_TOTAL: Name = Name::new("total energy", "Energie gesamt", "toplam enerjisi");

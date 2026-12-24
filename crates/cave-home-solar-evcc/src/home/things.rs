// SPDX-License-Identifier: Apache-2.0
//! What evcc says, as things to show in the home, and what of it can be set.

use super::state::{Said, State};
use cave_home_energy::{Kind, Lang, Name, Thing, number, tidy};
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::json;

pub const PLATFORM: &str = "evcc";

/// What a charge point can be doing.
const STATES: &[&str] = &["disconnected", "connected", "charging"];

/// Whether a car gets a little also without sun: always, or until it leaves.
const ALWAYS_CHARGE: &[&str] = &["off", "on", "once"];

/// The highest current that the page of evcc offers.
const MOST_AMPERES: f64 = 64.0;
/// The lowest one.
const LEAST_AMPERES: f64 = 0.125;

/// Something that can be set at a charge point, by its name in the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Knob {
    Mode,
    AlwaysCharge,
    LimitSoc,
    MinCurrent,
    MaxCurrent,
}

impl Knob {
    /// Its place behind `/api/loadpoints/1/`.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Mode => "mode",
            Self::AlwaysCharge => "alwayscharge",
            Self::LimitSoc => "limitsoc",
            Self::MinCurrent => "mincurrent",
            Self::MaxCurrent => "maxcurrent",
        }
    }
}

/// Something to show, and how it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub thing: Thing,
    pub state: Option<String>,
    pub more: Attributes,
    /// How it is set, if it can be.
    pub knob: Option<Knob>,
}

/// A device with its things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    /// What the unique ids of its things begin with.
    pub prefix: String,
    /// The place of the charge point, from 0.
    pub loadpoint: Option<usize>,
    pub info: DeviceInfo,
    pub shown: Vec<Shown>,
    language: Lang,
}

impl Shelf {
    fn put(&mut self, id: &str, kind: Kind, name: Name, state: Option<String>) -> &mut Shown {
        self.shown.push(Shown {
            thing: Thing {
                unique_id: format!("{}{id}", self.prefix),
                kind,
                name: name.text(self.language).to_owned(),
            },
            state,
            more: Attributes::new(),
            knob: None,
        });
        // It is not empty: the last one has just been put there.
        let last = self.shown.len() - 1;
        &mut self.shown[last]
    }

    fn value(&mut self, id: &str, kind: Kind, name: Name, value: Option<f64>) {
        self.put(id, kind, name, value.and_then(number));
    }

    fn setting(
        &mut self,
        knob: Knob,
        name: Name,
        (class, unit): (&str, &str),
        (least, most, step): (f64, f64, f64),
        value: Option<f64>,
    ) {
        let shown = self.put(knob.path(), Kind::Setting, name, value.and_then(number));
        let more = [
            ("min", json!(least)),
            ("max", json!(most)),
            ("step", json!(step)),
            ("mode", json!("auto")),
            ("unit_of_measurement", json!(unit)),
            ("device_class", json!(class)),
        ];
        let more = more.into_iter().filter(|(_, value)| *value != "");
        shown.more = more.map(|(name, value)| (name.to_owned(), value)).collect();
        shown.knob = Some(knob);
    }
}

/// Everything there is to show of the evcc that the household calls `id`: the
/// house, and each charge point.
pub fn shelves(state: &State, id: &str, language: Lang) -> Vec<Shelf> {
    let mut shelves = vec![house(state.site(), id, language)];
    for (place, point) in state.loadpoints() {
        shelves.push(loadpoint(point, place, id, language));
    }
    shelves
}

fn house(says: Said<'_>, id: &str, language: Lang) -> Shelf {
    let name = says.text("siteTitle").and_then(tidy);
    let mut shelf = Shelf {
        prefix: format!("{id}_"),
        loadpoint: None,
        info: DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), id.to_owned())],
            name: name.or_else(|| Some(PLATFORM.to_owned())),
            manufacturer: Some(PLATFORM.to_owned()),
            sw_version: says.text("version").and_then(tidy),
            ..DeviceInfo::default()
        },
        shown: Vec::new(),
        language,
    };
    let grid = says.inner("grid");
    let of_grid = |key| grid.and_then(|grid| grid.number(key));
    let counter = |inner: Option<Said<'_>>, key| inner.and_then(|inner| inner.counter(key));
    shelf.value("grid_power", Kind::Power, GRID_POWER, of_grid("power"));
    let taken = counter(grid, "energy");
    shelf.value("grid_energy", Kind::Energy, GRID_TAKEN, taken);
    let given = counter(grid, "returnEnergy");
    shelf.value("grid_return_energy", Kind::Energy, GRID_GIVEN, given);
    shelf.value("pv_power", Kind::Power, SOLAR_POWER, says.number("pvPower"));
    let energy = says.counter("pvEnergy");
    shelf.value("pv_energy", Kind::Energy, SOLAR_ENERGY, energy);
    shelf.value(
        "home_power",
        Kind::Power,
        HOME_POWER,
        says.number("homePower"),
    );
    // Before version 0.310 the numbers of the battery stood next to it.
    let battery = says.inner("battery");
    let of_battery = |key, before| {
        let value = battery.and_then(|battery| battery.number(key));
        value.or_else(|| says.number(before))
    };
    // Without a battery these are 0, and there is no battery at 0 %.
    let charge = of_battery("soc", "batterySoc").filter(|charge| *charge > 0.0);
    let power = of_battery("power", "batteryPower");
    let has_battery = battery.is_some() || charge.is_some();
    let power = power.filter(|_| has_battery);
    shelf.value("battery_power", Kind::Power, BATTERY_POWER, power);
    shelf.value("battery_soc", Kind::Charge, BATTERY_CHARGE, charge);
    let given = counter(battery, "energy").or_else(|| says.counter("batteryEnergy"));
    shelf.value("battery_energy", Kind::Energy, BATTERY_GIVEN, given);
    let taken = counter(battery, "returnEnergy");
    shelf.value("battery_return_energy", Kind::Energy, BATTERY_TAKEN, taken);
    shelf
}

fn loadpoint(says: Said<'_>, place: usize, id: &str, language: Lang) -> Shelf {
    let count = place + 1;
    let name = says.text("title").and_then(tidy);
    let name = name.unwrap_or_else(|| format!("{} {count}", CHARGE_POINT.text(language)));
    let key = format!("{id}_loadpoint_{count}");
    let mut shelf = Shelf {
        prefix: format!("{key}_"),
        loadpoint: Some(place),
        info: DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), key)],
            name: Some(name),
            manufacturer: Some(PLATFORM.to_owned()),
            via_device: Some((PLATFORM.to_owned(), id.to_owned())),
            ..DeviceInfo::default()
        },
        shown: Vec::new(),
        language,
    };
    let power = says.number("chargePower");
    shelf.value("charge_power", Kind::Power, CHARGE_POWER, power);
    let state = if says.is("charging") {
        Some(STATES[2])
    } else if says.is("connected") {
        Some(STATES[1])
    } else {
        says.has("connected").then_some(STATES[0])
    };
    let state = state.map(str::to_owned);
    let status = shelf.put("status", Kind::Word(STATES), STATUS, state);
    if let Some(car) = says.text("vehicleTitle").and_then(tidy) {
        status.more = Attributes::from([("vehicle".to_owned(), json!(car))]);
    }
    let session = says.number("sessionEnergy");
    let session = session.or_else(|| says.number("chargedEnergy"));
    let session = session.map(|energy| energy / 1000.0);
    shelf.value("session_energy", Kind::Energy, SESSION_ENERGY, session);
    let total = says.counter("chargeTotalImport");
    shelf.value("total_energy", Kind::Energy, TOTAL_ENERGY, total);

    let modes = modes(says);
    let mode = says.text("mode").filter(|mode| modes.contains(mode));
    let choice = shelf.put("mode", Kind::Choice, MODE, mode.map(str::to_owned));
    choice.more = Attributes::from([("options".to_owned(), json!(modes))]);
    choice.knob = Some(Knob::Mode);
    // A socket that is only switched has no least current to charge with.
    if says.has("alwaysCharge") && !says.is("chargerFeatureSwitchDevice") {
        let state = says.text("alwaysCharge");
        let state = state.filter(|state| ALWAYS_CHARGE.contains(state));
        let path = Knob::AlwaysCharge.path();
        let choice = shelf.put(path, Kind::Choice, ALWAYS, state.map(str::to_owned));
        choice.more = Attributes::from([("options".to_owned(), json!(ALWAYS_CHARGE))]);
        choice.knob = Some(Knob::AlwaysCharge);
    }

    // A heat pump at a charge point has degrees where a car has percent, and
    // a socket that is only switched has no current.
    if !says.is("chargerFeatureHeating") {
        let charge = says.number("vehicleSoc").filter(|charge| *charge > 0.0);
        shelf.value("vehicle_soc", Kind::Charge, CAR_CHARGE, charge);
        shelf.setting(
            Knob::LimitSoc,
            LIMIT,
            ("", "%"),
            (0.0, 100.0, 1.0),
            says.number("limitSoc"),
        );
    }
    if !says.is("chargerFeatureSwitchDevice") {
        let (least, most) = (says.number("minCurrent"), says.number("maxCurrent"));
        shelf.setting(
            Knob::MinCurrent,
            LEAST_CURRENT,
            ("current", "A"),
            (LEAST_AMPERES, most.unwrap_or(MOST_AMPERES), LEAST_AMPERES),
            least,
        );
        shelf.setting(
            Knob::MaxCurrent,
            MOST_CURRENT,
            ("current", "A"),
            (least.unwrap_or(LEAST_AMPERES), MOST_AMPERES, 1.0),
            most,
        );
    }
    shelf
}

/// The modes this version of evcc has. Newer ones have one for the sun, and a
/// setting apart from it for a car that is always to get a little.
fn modes(says: Said<'_>) -> &'static [&'static str] {
    if says.has("alwaysCharge") {
        &["off", "smart", "now"]
    } else {
        &["off", "pv", "minpv", "now"]
    }
}

const GRID_POWER: Name = Name::new("Grid power", "Netzleistung", "Şebeke gücü");
const GRID_TAKEN: Name = Name::new(
    "Energy from the grid",
    "Energie aus dem Netz",
    "Şebekeden alınan enerji",
);
const GRID_GIVEN: Name = Name::new(
    "Energy to the grid",
    "Energie ins Netz",
    "Şebekeye verilen enerji",
);
const SOLAR_POWER: Name = Name::new("Solar power", "Solarleistung", "Güneş gücü");
const SOLAR_ENERGY: Name = Name::new("Solar energy", "Solarenergie", "Güneş enerjisi");
const HOME_POWER: Name = Name::new("Home power", "Leistung im Haus", "Ev gücü");
const BATTERY_POWER: Name = Name::new("Battery power", "Batterieleistung", "Batarya gücü");
const BATTERY_CHARGE: Name = Name::new(
    "Battery state of charge",
    "Ladestand der Batterie",
    "Batarya doluluğu",
);
const BATTERY_GIVEN: Name = Name::new(
    "Energy from the battery",
    "Energie aus der Batterie",
    "Bataryadan alınan enerji",
);
const BATTERY_TAKEN: Name = Name::new(
    "Energy into the battery",
    "Energie in die Batterie",
    "Bataryaya giden enerji",
);
const CHARGE_POINT: Name = Name::new("Charge point", "Ladepunkt", "Şarj noktası");
const CHARGE_POWER: Name = Name::new("Charging power", "Ladeleistung", "Şarj gücü");
const STATUS: Name = Name::new("Status", "Status", "Durum");
const SESSION_ENERGY: Name = Name::new(
    "Energy since plugging in",
    "Energie seit dem Einstecken",
    "Takıldığından beri enerji",
);
const TOTAL_ENERGY: Name = Name::new("Total energy", "Energie gesamt", "Toplam enerji");
const MODE: Name = Name::new("Mode", "Modus", "Mod");
const ALWAYS: Name = Name::new("Always charge", "Immer laden", "Her zaman şarj et");
const CAR_CHARGE: Name = Name::new("Car state of charge", "Ladestand Auto", "Araç doluluğu");
const LIMIT: Name = Name::new("Charge limit", "Ladegrenze", "Şarj sınırı");
const LEAST_CURRENT: Name = Name::new("Minimum current", "Mindeststrom", "En az akım");
const MOST_CURRENT: Name = Name::new("Maximum current", "Höchststrom", "En çok akım");

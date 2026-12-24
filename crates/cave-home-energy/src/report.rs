// SPDX-License-Identifier: Apache-2.0
//! What a day, a week or a month of the house was: what the roof has made, what
//! came and what went, and how much of what the house has taken was its own.
//!
//! It is worked out from what the counters have counted, an hour or a day at a
//! time, as the page for energy of Home Assistant does it (`data/energy.ts` of its
//! frontend, Apache-2.0). In each hour what has come is given to what has gone in a
//! fixed order, and those shares are added up: sun at noon is not what the house
//! has taken at night.

use crate::balance::DAY_SKEW;
use crate::house::EnergyConfig;
use std::collections::BTreeMap;

/// What the counters have counted, in kWh, by the sensor and by when the hour or
/// the day began, in milliseconds since 1970.
///
/// A counter of which nothing is known is not in it. One that is known and has nothing here has counted nothing: an
/// inverter at night.
pub type Measured = BTreeMap<String, BTreeMap<i64, f64>>;

/// What went through the meters, in kWh.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Flows {
    pub from_grid: f64,
    pub to_grid: f64,
    /// What the panels have made.
    pub sun: f64,
    pub from_battery: f64,
    pub to_battery: f64,
}

impl Flows {
    fn add(&mut self, other: &Self) {
        self.from_grid += other.from_grid;
        self.to_grid += other.to_grid;
        self.sun += other.sun;
        self.from_battery += other.from_battery;
        self.to_battery += other.to_battery;
    }
}

/// What the house has taken, in kWh, and where that came from.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Use {
    /// Below 0 if the meters do not add up.
    pub total: f64,
    pub sun: f64,
    pub battery: f64,
    pub grid: f64,
}

/// Move as much as there is on both sides out of them.
fn take(from: &mut f64, to: &mut f64) -> f64 {
    let amount = from.min(*to);
    *from -= amount;
    *to -= amount;
    amount
}

impl Use {
    /// What the house has taken while this went through the meters.
    ///
    /// What the grid gave beyond what the house took went into the battery, and
    /// the rest of that came from the sun. What went to the grid came from the sun
    /// first, and then from the battery. The house has what is left, the sun first
    /// and the grid last (`computeConsumptionSingle`).
    #[must_use]
    pub fn of(flows: &Flows) -> Self {
        let mut sun = flows.sun.max(0.0);
        let mut from_grid = flows.from_grid.max(0.0);
        let mut from_battery = flows.from_battery.max(0.0);
        let mut to_grid = flows.to_grid.max(0.0);
        let mut to_battery = flows.to_battery.max(0.0);
        let total = from_grid + sun + from_battery - to_grid - to_battery;
        let mut wanted = total.max(0.0);

        let mut beyond = (from_grid - wanted).max(0.0);
        from_grid -= take(&mut beyond, &mut to_battery);
        take(&mut sun, &mut to_battery);
        take(&mut sun, &mut to_grid);
        take(&mut from_battery, &mut to_grid);
        take(&mut from_grid, &mut to_battery);
        Self {
            total,
            sun: take(&mut sun, &mut wanted),
            battery: take(&mut from_battery, &mut wanted),
            grid: take(&mut from_grid, &mut wanted),
        }
    }

    fn add(&mut self, other: &Self) {
        self.total += other.total;
        self.sun += other.sun;
        self.battery += other.battery;
        self.grid += other.grid;
    }
}

/// An hour or a day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    /// In milliseconds since 1970.
    pub start: i64,
    pub flows: Flows,
    pub used: Use,
}

/// A part of the house.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Grid,
    Roof,
    Battery,
    Car,
}

/// What a stretch of time was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Its hours or its days, in which anything is known. There is none if what
    /// the house has taken is not known.
    pub slots: Vec<Slot>,
    /// All of it together. What belongs to a part that is [missing](Self::missing)
    /// is 0 and means nothing.
    pub flows: Flows,
    /// What the house has taken. `None` if a part it needs is not known.
    pub used: Option<Use>,
    /// What went into cars, which is a part of what the house has taken. `None`
    /// without one.
    pub cars: Option<f64>,
    /// The parts of the house with a counter of which nothing is known, or
    /// without one that is needed. The grid is one as well if the house would have
    /// taken less than nothing.
    pub missing: Vec<Part>,
    /// The parts of which everything is known.
    known: Vec<Part>,
}

impl Report {
    /// What `measured` says about the house in `config`.
    #[must_use]
    pub fn of(config: &EnergyConfig, measured: &Measured) -> Self {
        let mut report = Self::default();
        for (part, is_there, counters) in parts(config) {
            let is_known = |counter: Option<&String>| {
                counter.is_some_and(|counter| measured.contains_key(counter))
            };
            if is_there && counters.iter().copied().all(is_known) {
                report.known.push(part);
            } else if is_there || part == Part::Grid {
                // Without a meter for the grid nobody knows what the house takes.
                report.missing.push(part);
            }
        }
        let is_behind = config
            .batteries
            .iter()
            .any(|battery| battery.behind.is_some());
        if is_behind && !report.has(Part::Battery) {
            // What its inverter gives is not what the panels have made.
            report.known.retain(|part| *part != Part::Roof);
        }
        let mut slots: BTreeMap<i64, Flows> = BTreeMap::new();
        let mut add = |counter: Option<&String>, sign: f64, field: fn(&mut Flows) -> &mut f64| {
            let rows = counter.and_then(|counter| measured.get(counter));
            for (start, amount) in rows.into_iter().flatten() {
                *field(slots.entry(*start).or_default()) += sign * amount;
            }
        };
        if let Some(grid) = config.grid.as_ref().filter(|_| report.has(Part::Grid)) {
            add(grid.taken.as_ref(), 1.0, |flows| &mut flows.from_grid);
            add(grid.given.as_ref(), 1.0, |flows| &mut flows.to_grid);
        }
        for roof in config.roofs.iter().filter(|_| report.has(Part::Roof)) {
            add(roof.energy.as_ref(), 1.0, |flows| &mut flows.sun);
        }
        for battery in config
            .batteries
            .iter()
            .filter(|_| report.has(Part::Battery))
        {
            let (given, taken) = (battery.given.as_ref(), battery.taken.as_ref());
            add(given, 1.0, |flows| &mut flows.from_battery);
            add(taken, 1.0, |flows| &mut flows.to_battery);
            if battery.behind.is_some() {
                // What that inverter gives has the battery in it.
                add(given, -1.0, |flows| &mut flows.sun);
                add(taken, 1.0, |flows| &mut flows.sun);
            }
        }
        let is_known = report.missing.iter().all(|part| *part == Part::Car);
        let mut used = Use::default();
        for (start, flows) in slots {
            report.flows.add(&flows);
            if is_known {
                let slot = Slot {
                    start,
                    flows,
                    used: Use::of(&flows),
                };
                used.add(&slot.used);
                report.slots.push(slot);
            }
        }
        report.used = is_known.then_some(used);
        if used.total < -DAY_SKEW {
            // More has gone out of the house than has come in: a meter counts the
            // other way around, or a part of the roof is not named.
            (report.used, report.slots) = (None, Vec::new());
            report.known.retain(|part| *part != Part::Grid);
            report.missing.insert(0, Part::Grid);
        }
        let cars = config.cars.iter().filter_map(|car| car.energy.as_ref());
        let cars = cars.filter_map(|counter| measured.get(counter));
        report.cars = report
            .has(Part::Car)
            .then(|| cars.flat_map(BTreeMap::values).sum());
        report
    }

    /// Whether the house has this part and everything about it is known.
    #[must_use]
    pub fn has(&self, part: Part) -> bool {
        self.known.contains(&part)
    }

    /// How much of what the house has taken did not come from the grid, from 0 to
    /// 1. `None` if that is not known, or if it has taken nothing.
    #[must_use]
    pub fn own(&self) -> Option<f64> {
        let total = self.used?.total;
        (total > 0.0).then(|| 1.0 - (self.flows.from_grid / total).clamp(0.0, 1.0))
    }
}

/// Every part, whether the house has it, and the counters it needs, `None` for one
/// the household has not named. Where nothing but the grid gives, nothing goes
/// there.
fn parts(config: &EnergyConfig) -> [(Part, bool, Vec<Option<&String>>); 4] {
    let EnergyConfig {
        grid,
        roofs,
        batteries,
        cars,
        ..
    } = config;
    let can_give = !roofs.is_empty() || !batteries.is_empty();
    let of_grid = grid.iter().flat_map(|grid| {
        let given = grid.given.as_ref();
        let given = (can_give || given.is_some()).then_some(given);
        [Some(grid.taken.as_ref()), given].into_iter().flatten()
    });
    let of_batteries = batteries
        .iter()
        .flat_map(|battery| [battery.given.as_ref(), battery.taken.as_ref()]);
    let of_roofs = roofs.iter().map(|roof| roof.energy.as_ref());
    let of_cars = cars.iter().map(|car| car.energy.as_ref());
    [
        (Part::Grid, grid.is_some(), of_grid.collect()),
        (Part::Roof, !roofs.is_empty(), of_roofs.collect()),
        (Part::Battery, !batteries.is_empty(), of_batteries.collect()),
        (Part::Car, !cars.is_empty(), of_cars.collect()),
    ]
}

impl EnergyConfig {
    /// The part of the house that the counter `meter` belongs to.
    #[must_use]
    pub fn part_of(&self, meter: &str) -> Option<Part> {
        let mut parts = parts(self).into_iter();
        let part = parts.find(|(.., counters)| {
            let mut counters = counters.iter().flatten();
            counters.any(|counter| *counter == meter)
        });
        part.map(|(part, ..)| part)
    }

    /// The counters of the house, which a [`Report`] is made from.
    #[must_use]
    pub fn meters(&self) -> Vec<String> {
        let all = parts(self).into_iter().flat_map(|(.., counters)| counters);
        all.flatten().cloned().collect()
    }
}

/// `amount` of a `unit` of energy in kWh, `None` for a unit that is none
/// (`EnergyConverter`, `util/unit_conversion.py`).
#[must_use]
pub fn to_kwh(amount: f64, unit: &str) -> Option<f64> {
    const JOULES: f64 = 3.6e6;
    const CALORIE: f64 = 4.184;
    let one = match unit {
        "mWh" => 1e-6,
        "Wh" => 1e-3,
        "kWh" => 1.0,
        "MWh" => 1e3,
        "GWh" => 1e6,
        "TWh" => 1e9,
        "J" => 1.0 / JOULES,
        "kJ" => 1e3 / JOULES,
        "MJ" => 1e6 / JOULES,
        "GJ" => 1e9 / JOULES,
        "cal" => CALORIE / JOULES,
        "kcal" => 1e3 * CALORIE / JOULES,
        "Mcal" => 1e6 * CALORIE / JOULES,
        "Gcal" => 1e9 * CALORIE / JOULES,
        "thm" => 1.054_804e8 / JOULES,
        _ => return None,
    };
    Some(amount * one)
}

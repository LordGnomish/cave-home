// SPDX-License-Identifier: Apache-2.0
//! `energy:`: which sensor stands for which part of the house, for what the roof
//! gives and what the house takes ([`cave_home_energy`]).
//!
//! In Home Assistant a person says this on a page and not in a file.
//! `energy_from` and `energy_to` are the `stat_energy_from` and `stat_energy_to`
//! that it keeps then (`components/energy/data.py`): what comes from the grid or
//! out of the battery, and what goes there.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::memory::Memory;
use cave_home_configuration::{Block, Expected, Findings, Node, Place, Value};
use cave_home_energy::{Battery, Car, Energy, EnergyConfig, Flow, Grid, Roof};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;

/// Where the counters of the day are kept, in the data folder.
const FILE_NAME: &str = "energy.json";

pub struct Balance;

/// It runs, and the page knows its counters.
pub struct Counts {
    energy: Energy,
    memory: Memory,
}

impl Adapter for Balance {
    const NAME: &'static str = "the energy of your home";
    type Settings = EnergyConfig;
    type Running = Counts;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<EnergyConfig> {
        reading.section("energy", |section| settings(section, home))
    }

    fn start(
        settings: &EnergyConfig,
        with: &With,
    ) -> impl Future<Output = Result<Counts, NotNow>> + Send {
        let config = EnergyConfig {
            file: Some(with.folder.join(FILE_NAME)),
            ..settings.clone()
        };
        let started = Energy::start(config.clone(), &with.home);
        let memory = with.memory.clone();
        async move {
            let mut energy = started.map_err(|error| NotNow::Never(error.to_string()))?;
            // The rules, which are read next, find its sensors.
            energy.first_look().await;
            memory.counts_with(Some(config));
            Ok(Counts { energy, memory })
        }
    }

    async fn stop(Counts { energy, memory }: Counts) {
        memory.counts_with(None);
        energy.stop().await;
    }
}

/// Reads the names of sensors, and knows which ones it has read: one that stands
/// for two parts of the house would be counted twice.
struct Sensors<'s> {
    found: &'s Findings,
    seen: RefCell<BTreeMap<String, Place>>,
}

impl Sensors<'_> {
    fn name(node: &Node) -> Result<String, Expected> {
        let id = node.to_text().unwrap_or_default().trim().to_lowercase();
        let is_one = id
            .strip_prefix("sensor.")
            .is_some_and(|name| !name.is_empty());
        let expected = Expected::Said("the name of a sensor, such as `sensor.roof_ac_power`");
        is_one.then_some(id).ok_or(expected)
    }

    fn once(&self, block: &Block<'_>, field: &'static str, id: String) -> String {
        let place = block.field(field).map(|field| field.value.place.clone());
        if let Some(place) = place {
            let mut seen = self.seen.borrow_mut();
            if let Some(first) = seen.get(&id) {
                let what = format!(
                    "`{id}` stands for a part of your home in {first} already, and would be \
                     counted twice"
                );
                self.found.problem(&place, what);
            } else {
                seen.insert(id.clone(), place);
            }
        }
        id
    }

    /// The sensor in a field that has to be there.
    fn needed(&self, block: &Block<'_>, field: &'static str) -> Option<String> {
        let id = block.needed(field, Self::name)?;
        Some(self.once(block, field, id))
    }

    /// The sensor in a field that can be left out.
    fn take(&self, block: &Block<'_>, field: &'static str) -> Option<String> {
        let id = block.take(field, Self::name)?;
        Some(self.once(block, field, id))
    }

    /// Its power, which can count the other way around.
    fn flow(&self, block: &Block<'_>) -> Option<Flow> {
        let inverted = block.take("inverted", Node::to_bool).unwrap_or_default();
        let entity = self.needed(block, "power")?;
        Some(Flow { entity, inverted })
    }
}

fn settings(section: &Section<'_>, home: &HomeSettings) -> Option<EnergyConfig> {
    let found = section.found;
    let node = section.one()?;
    if matches!(node.value, Value::Nothing) {
        // Home Assistant has this section for everybody.
        let what = "your home works out its energy when it knows a sensor for it, as in `grid: \
                    {power: sensor.meter_power}`";
        found.note(&node.place, what);
        return None;
    }
    let house = node.block("the energy of your home", found)?;
    let sensors = Sensors {
        found,
        seen: RefCell::default(),
    };
    let parts = |name| {
        let field = house.field(name).into_iter();
        field.flat_map(|field| field.value.items())
    };
    let grid = house.field("grid").and_then(|field| {
        let block = field.value.block("your grid", found)?;
        let power = sensors.flow(&block);
        let (taken, given) = (
            sensors.take(&block, "energy_from"),
            sensors.take(&block, "energy_to"),
        );
        block.finish();
        Some(Grid {
            power: power?,
            taken,
            given,
        })
    });
    let mut roofs = Vec::new();
    for node in parts("roofs") {
        let Some(block) = node.block("a roof", found) else {
            continue;
        };
        let (power, energy) = (
            sensors.needed(&block, "power"),
            sensors.take(&block, "energy"),
        );
        block.finish();
        roofs.extend(power.map(|power| Roof { power, energy }));
    }
    let mut batteries = Vec::new();
    for node in parts("batteries") {
        let Some(block) = node.block("a battery", found) else {
            continue;
        };
        let power = sensors.flow(&block);
        let (given, taken) = (
            sensors.take(&block, "energy_from"),
            sensors.take(&block, "energy_to"),
        );
        let behind = block.take("behind", |node| {
            let id = Sensors::name(node)?;
            let roof = roofs.iter().position(|roof: &Roof| roof.power == id);
            roof.ok_or(Expected::Said(
                "the `power` of one of your `roofs`, whose inverter the battery is behind",
            ))
        });
        block.finish();
        batteries.extend(power.map(|power| Battery {
            power,
            given,
            taken,
            behind,
        }));
    }
    let mut cars = Vec::new();
    for node in parts("cars") {
        let Some(block) = node.block("a wallbox", found) else {
            continue;
        };
        let (power, energy) = (
            sensors.needed(&block, "power"),
            sensors.take(&block, "energy"),
        );
        block.finish();
        cars.extend(power.map(|power| Car { power, energy }));
    }
    let names_nothing = |name| parts(name).next().is_none();
    if ["grid", "roofs", "batteries", "cars"]
        .into_iter()
        .all(names_nothing)
    {
        let what = "the energy of your home needs a sensor for one part of it at least, as in \
                    `grid: {power: sensor.meter_power}`";
        found.problem(house.place(), what);
    }
    house.finish();
    Some(EnergyConfig {
        grid,
        roofs,
        batteries,
        cars,
        language: house::language(home),
        ..EnergyConfig::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_energy::Lang;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(fields: &str) -> std::io::Result<(Option<EnergyConfig>, Vec<String>)> {
        let mut reading = home_with(&format!("energy:\n{fields}"))?;
        let home = HomeSettings {
            language: Some("tr".to_owned()),
            ..HomeSettings::default()
        };
        let settings = Balance::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    const HOUSE: &str = "  grid:
    power: sensor.meter
    inverted: true
    energy_from: sensor.meter_in
    energy_to: sensor.meter_out
  roofs:
    - power: sensor.garage
    - power: sensor.roof
      energy: sensor.roof_total
  batteries:
    power: sensor.battery
    energy_from: sensor.battery_out
    energy_to: sensor.battery_in
    behind: sensor.roof
  cars:
    - power: sensor.wallbox
      energy: sensor.wallbox_total
";

    #[test]
    fn a_house_with_everything() -> TestResult {
        let name = |name: &str| Some(format!("sensor.{name}"));
        let (settings, told) = read(HOUSE)?;
        assert_eq!(told, [""; 0]);
        let settings = settings.ok_or("no house")?;
        assert_eq!(settings.language, Lang::Tr);
        let grid = settings.grid.ok_or("no grid")?;
        assert_eq!(Some(grid.power.entity), name("meter"));
        assert!(grid.power.inverted);
        assert_eq!(
            (grid.taken, grid.given),
            (name("meter_in"), name("meter_out"))
        );
        assert_eq!(settings.roofs.len(), 2);
        assert_eq!(settings.roofs[1].energy, name("roof_total"));
        let battery = settings.batteries.first().ok_or("no battery")?;
        assert_eq!(battery.behind, Some(1));
        assert!(!battery.power.inverted);
        assert_eq!(battery.given, name("battery_out"));
        assert_eq!(battery.taken, name("battery_in"));
        assert_eq!(settings.cars[0].energy, name("wallbox_total"));
        Ok(())
    }

    #[test]
    fn what_is_wrong_is_told_with_its_line() -> TestResult {
        for (from, to, expected) in [
            (
                "power: sensor.wallbox\n",
                "power: sensor.roof\n",
                "line 17: `sensor.roof` stands for a part of your home in configuration.yaml, \
                 line 9 already, and would be counted twice",
            ),
            (
                "behind: sensor.roof\n",
                "behind: sensor.shed\n",
                "line 15: `behind` needs the `power` of one of your `roofs`, whose inverter the \
                 battery is behind, not `sensor.shed`",
            ),
            (
                "power: sensor.meter\n",
                "power: switch.meter\n",
                "line 3: `power` needs the name of a sensor, such as `sensor.roof_ac_power`, not \
                 `switch.meter`",
            ),
        ] {
            let (settings, told) = read(&HOUSE.replacen(from, to, 1))?;
            assert!(settings.is_none(), "{to}");
            assert_eq!(told, [expected]);
        }
        // As Home Assistant has it: a section that says nothing is no mistake.
        let mut empty = home_with("energy:\n")?;
        assert!(Balance::read(&mut empty, &HomeSettings::default()).is_none());
        let lines = empty.finish().lines().join("\n");
        assert!(lines.contains("when it knows a sensor for it"), "{lines}");
        assert!(!lines.contains("starts without"), "{lines}");
        let (settings, told) = read("  roofs: []\n")?;
        assert!(settings.is_none());
        assert!(told[0].contains("needs a sensor for one part"), "{told:?}");
        Ok(())
    }
}

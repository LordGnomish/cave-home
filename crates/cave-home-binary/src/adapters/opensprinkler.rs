// SPDX-License-Identifier: Apache-2.0
//! `opensprinkler:`: the controller of a garden, or several of them. What stands
//! there is in `docs/devices/opensprinkler.md`. Home Assistant 2026.5.2 has no
//! section of this name.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Node};
use cave_home_water::opensprinkler::{
    Address, ControllerSettings, Language, OpenSprinkler, OpenSprinklerConfig, Password, VolumeUnit,
};
use std::collections::BTreeMap;
use std::time::Duration;

pub struct Garden;

/// The file that keeps how long a station runs when somebody opens it.
const FILE_NAME: &str = "opensprinkler.json";

/// How long the home waits at its start for what is in the garden, so that the
/// rules find it.
const FIRST_ANSWER: Duration = Duration::from_secs(3);

const HOST: Expected = Expected::Said("the address of your OpenSprinkler, such as `192.0.2.30`");

/// The most stations a controller can have in the home.
const MOST_STATIONS: i64 = 256;

impl Adapter for Garden {
    const NAME: &'static str = "your OpenSprinkler";
    type Settings = OpenSprinklerConfig;
    type Running = OpenSprinkler;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<OpenSprinklerConfig> {
        let controllers = reading.section("opensprinkler", controllers)?;
        Some(OpenSprinklerConfig {
            controllers,
            language: language(home),
            ..OpenSprinklerConfig::default()
        })
    }

    async fn start(settings: &OpenSprinklerConfig, with: &With) -> Result<OpenSprinkler, NotNow> {
        for controller in &settings.controllers {
            let address = &controller.address;
            let line = format!("your home connects to your OpenSprinkler at {address}");
            log_line(&with.hiding.without_secrets(&line));
        }
        let config = OpenSprinklerConfig {
            memory: Some(with.folder.join(FILE_NAME)),
            ..settings.clone()
        };
        let started = OpenSprinkler::start(config, &with.home);
        let running = started.map_err(|error| NotNow::Never(error.to_string()))?;
        running.settled(FIRST_ANSWER).await;
        Ok(running)
    }

    async fn stop(running: OpenSprinkler) {
        running.stop().await;
    }
}

/// The language of the home, if the names in the garden are there in it.
fn language(home: &HomeSettings) -> Language {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "de" => Language::German,
        "tr" => Language::Turkish,
        _ => Language::English,
    }
}

fn controllers(section: &Section<'_>) -> Option<Vec<ControllerSettings>> {
    let mut controllers: Vec<ControllerSettings> = Vec::new();
    let mut is_empty = true;
    for node in section.items() {
        is_empty = false;
        let Some(controller) = controller(node, section) else {
            continue;
        };
        if controllers
            .iter()
            .any(|known| known.address == controller.address)
        {
            let what = "this OpenSprinkler stands here twice";
            section.found.problem(&node.place, what);
        }
        controllers.push(controller);
    }
    if is_empty {
        // The name alone, with nothing behind it: say what it needs.
        controller(section.one()?, section);
    }
    Some(controllers).filter(|controllers| !controllers.is_empty())
}

fn controller(node: &Node, section: &Section<'_>) -> Option<ControllerSettings> {
    let block = node.block("your OpenSprinkler", section.found)?;
    let host = block.needed("host", |node| {
        let address = node.to_text().ok().and_then(|text| text.parse().ok());
        address.ok_or(HOST)
    });
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    let port = port.and_then(|port| u16::try_from(port).ok());
    let password = block.take("password", |node| node.to_text().map(Password::new));
    let name = name(&block);
    let unit = block.take("volume_unit", |node| node.to_word(&["L", "gal"]));
    let stations = stations(&block, section);
    block.finish();
    let host: Address = host?;
    let port = port.unwrap_or_else(|| host.port());
    let address = Address::new(host.host(), port).ok()?;
    let mut settings = ControllerSettings::new(address);
    settings.password = password;
    settings.name = name;
    settings.stations = stations;
    if unit == Some("gal") {
        settings.volume = VolumeUnit::Gallons;
    }
    Some(settings)
}

/// The field `name`, which is no empty one.
fn name(block: &Block<'_>) -> Option<String> {
    block.take("name", |node| {
        let name = node.to_text()?.trim();
        let is_one = !name.is_empty();
        is_one.then(|| name.to_owned()).ok_or(Expected::Text)
    })
}

/// The names of stations, by their number.
fn stations(block: &Block<'_>, section: &Section<'_>) -> BTreeMap<usize, String> {
    let mut stations = BTreeMap::new();
    let nodes = block.field("stations").map(|field| field.value.items());
    for node in nodes.unwrap_or_default() {
        let Some(block) = node.block("a station", section.found) else {
            continue;
        };
        let number = block.needed("station", |node| node.to_whole(1..=MOST_STATIONS));
        if block.field("name").is_none() {
            // The sentence for what is missing.
            block.needed("name", |_| Ok(()));
        }
        let name = name(&block);
        block.finish();
        let number = number.and_then(|number| usize::try_from(number).ok());
        let Some((number, name)) = number.zip(name) else {
            continue;
        };
        if stations.insert(number, name).is_some() {
            let what = format!("station {number} has a name already");
            section.found.problem(&node.place, what);
        }
    }
    stations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_garden_is_as_it_stands_in_the_section() -> TestResult {
        let mut reading = home_with(
            "opensprinkler: [{host: 192.0.2.30, name: Back, volume_unit: GAL, stations: [{station: \
             3, name: Roses}]}, {host: \"garden.example.org:81\", password: a}, {host: \
             192.0.2.31, port: 8080}]\n",
        )?;
        let home = HomeSettings {
            language: Some("de-AT".to_owned()),
            ..HomeSettings::default()
        };
        let settings = Garden::read(&mut reading, &home).ok_or("no garden")?;
        assert_eq!(told(reading), [""; 0]);
        assert_eq!(settings.language, Language::German);
        let mut first = ControllerSettings::new("192.0.2.30".parse()?);
        first.name = Some("Back".to_owned());
        first.volume = VolumeUnit::Gallons;
        first.stations = BTreeMap::from([(3, "Roses".to_owned())]);
        let mut second = ControllerSettings::new("garden.example.org:81".parse()?);
        second.password = Some(Password::new("a"));
        let third = ControllerSettings::new("192.0.2.31:8080".parse()?);
        assert_eq!(settings.controllers, [first, second, third]);
        Ok(())
    }

    #[test]
    fn a_home_without_the_section_has_no_garden() -> TestResult {
        let mut reading = home_with("knx:\n")?;
        assert!(Garden::read(&mut reading, &HomeSettings::default()).is_none());
        let mut reading = home_with("opensprinkler:\n")?;
        assert!(Garden::read(&mut reading, &HomeSettings::default()).is_none());
        let expected = "line 1: your OpenSprinkler needs `host`";
        assert_eq!(told(reading), [expected]);
        Ok(())
    }
}

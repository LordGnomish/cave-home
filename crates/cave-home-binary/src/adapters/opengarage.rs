// SPDX-License-Identifier: Apache-2.0
//! `opengarage:`: a garage door with an `OpenGarage`, or several in a list. The
//! fields are those that Home Assistant 2026.5.2 asks for in its dialogue. What
//! a person writes stands in `docs/devices/opengarage.md`.

use super::somfy::{first_word, host_in, port_in, secret_in};
use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Expected, Findings, Node};
use cave_home_cover::garage::{Garage, GarageConfig, GarageStatus, Key};

pub struct OpenGarage;

impl Adapter for OpenGarage {
    const NAME: &'static str = "your garage door";
    type Settings = Vec<GarageConfig>;
    type Running = Vec<Garage>;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Vec<GarageConfig>> {
        reading.section("opengarage", settings)
    }

    async fn start(settings: &Vec<GarageConfig>, with: &With) -> Result<Vec<Garage>, NotNow> {
        let started = settings.iter().map(|one| {
            let line = format!("your home connects to your garage door at {}", one.host);
            log_line(&with.hiding.without_secrets(&line));
            Garage::start(one, &with.home)
        });
        let started: Result<Vec<Garage>, _> = started.collect();
        let garages = started.map_err(|error| NotNow::Never(error.to_string()))?;
        let is_trying = |garage: &Garage| garage.status() == GarageStatus::Connecting;
        first_word(|| !garages.iter().any(is_trying)).await;
        Ok(garages)
    }

    async fn stop(running: Vec<Garage>) {
        for garage in running {
            garage.stop().await;
        }
    }
}

fn settings(section: &Section<'_>) -> Option<Vec<GarageConfig>> {
    let mut doors: Vec<GarageConfig> = Vec::new();
    for node in section.items() {
        let Some(door) = door(node, section.found) else {
            continue;
        };
        let is_there = |one: &GarageConfig| one.host == door.host && one.port == door.port;
        if doors.iter().any(is_there) {
            let what = "there is a garage door with this address already";
            section.found.problem(&node.place, what);
        }
        doors.push(door);
    }
    (!doors.is_empty()).then_some(doors)
}

fn door(node: &Node, found: &Findings) -> Option<GarageConfig> {
    let block = node.block("your garage door", found)?;
    let host = block.needed("host", |node| {
        let expected = Expected::Said("the address of your OpenGarage, such as `192.0.2.40`");
        host_in(node).ok_or(expected)
    });
    let port = port_in(&block);
    let what = "`device_key` needs the key from the settings of your OpenGarage";
    let key = secret_in(&block, "device_key", found, what, Key::new);
    let name = block.take("name", |node| {
        let name = node.to_text()?.trim();
        (!name.is_empty())
            .then(|| name.to_owned())
            .ok_or(Expected::Text)
    });
    block.finish();
    let door = GarageConfig::new(host?, key?);
    Some(GarageConfig {
        port: port.unwrap_or(door.port),
        name,
        ..door
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<Vec<GarageConfig>>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = OpenGarage::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn there_is_one_door_or_several() -> TestResult {
        let key = Key::new("example").ok_or("no key")?;
        let first = GarageConfig {
            name: Some("Garage".to_owned()),
            ..GarageConfig::new("192.0.2.40", key.clone())
        };
        let second = GarageConfig {
            port: 8080,
            ..GarageConfig::new("192.0.2.41", key)
        };
        let one = "{host: 192.0.2.40, device_key: example, name: Garage}";
        let other = "{host: 192.0.2.41, device_key: example, port: 8080}";
        let (settings, told) = read(&format!("opengarage: {one}\n"))?;
        assert_eq!((settings, told), (Some(vec![first.clone()]), vec![]));
        let (settings, told) = read(&format!("opengarage: [{one}, {other}]\n"))?;
        assert_eq!((settings, told), (Some(vec![first, second]), vec![]));
        Ok(())
    }

    #[test]
    fn a_mistake_is_a_sentence() -> TestResult {
        for (text, expected) in [
            (
                "opengarage:\n  host: 192.0.2.40\n",
                "line 2: your garage door needs `device_key`",
            ),
            (
                "opengarage:\n  host: 192.0.2.40\n  device_key: [example]\n",
                "line 3: `device_key` needs the key from the settings of your OpenGarage",
            ),
            (
                "opengarage:\n  host: a b\n  device_key: example\n",
                "line 2: `host` needs the address of your OpenGarage, such as `192.0.2.40`, not \
                 `a b`",
            ),
            (
                "opengarage:\n  - {host: a, device_key: example}\n  - {host: a, device_key: \
                 other}\n",
                "line 3: there is a garage door with this address already",
            ),
        ] {
            let (settings, told) = read(text)?;
            assert_eq!(settings, None, "{text}");
            assert_eq!(told, [expected], "{text}");
        }
        Ok(())
    }
}

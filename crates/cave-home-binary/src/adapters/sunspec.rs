// SPDX-License-Identifier: Apache-2.0
//! `sunspec:`: inverters, meters and batteries that speak `SunSpec` over Modbus
//! TCP. Home Assistant 2026.5.2 has no part with this name; `host`, `port` and
//! `scan_interval` are those of its other parts, and `units` are the numbers of
//! the devices behind one address.

use super::house::{self, Addresses};
use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::Field;
use cave_home_finder::{Kind, Known};
use cave_home_solar_sunspec::home::{Place, SunSpec, SunSpecConfig};
use cave_home_solar_sunspec::modbus::PORT;
use std::future::{Future, ready};
use std::path::Path;

pub struct Inverters;

impl Adapter for Inverters {
    const NAME: &'static str = "your inverters and meters with SunSpec";
    type Settings = SunSpecConfig;
    type Running = SunSpec;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<SunSpecConfig> {
        let config = reading.section("sunspec", |section| Some(settings(section, home)))?;
        (!config.places.is_empty()).then_some(config)
    }

    fn start(
        settings: &SunSpecConfig,
        with: &With,
    ) -> impl Future<Output = Result<SunSpec, NotNow>> + Send {
        for place in &settings.places {
            let line = format!("your home asks the inverter at {}", place.address);
            log_line(&with.hiding.without_secrets(&line));
        }
        let started = SunSpec::start(settings.clone(), &with.home);
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    fn known(settings: &SunSpecConfig, _: &Path) -> Vec<Known> {
        let places = settings.places.iter();
        let known = places.map(|place| house::known(Kind::SolarInverter, place.address.host()));
        known.collect()
    }

    async fn stop(running: SunSpec) {
        running.stop().await;
    }
}

fn settings(section: &Section<'_>, home: &HomeSettings) -> SunSpecConfig {
    let mut places: Vec<Place> = Vec::new();
    let mut addresses = Addresses::default();
    for node in house::devices(section, "sunspec") {
        let Some(block) = house::block(node, "an inverter", section.found) else {
            continue;
        };
        let address = house::address(&block, PORT, section.found);
        let asked = house::pace(&block);
        let units = block.field("units").map_or_else(
            || vec![1],
            |field| {
                let number = |node| {
                    let unit = section
                        .found
                        .value("units", node, |node| node.to_whole(1..=247));
                    unit.and_then(|unit| u8::try_from(unit).ok())
                };
                field.value.items().iter().filter_map(number).collect()
            },
        );
        let is_empty = |field: &Field| field.value.items().is_empty();
        if block.field("units").is_some_and(is_empty) {
            let what = "`units` needs the number of the device, which is `1` for most";
            section.found.problem(block.place(), what);
        }
        block.finish();
        let Some(address) = address else { continue };
        // Many inverters take one connection only, whoever is behind them.
        if addresses.has(&address, asked, &node.place, true, section.found) {
            if let Some(place) = places.iter_mut().find(|place| place.address == address) {
                let new = units.into_iter().filter(|unit| !place.units.contains(unit));
                let new: Vec<u8> = new.collect();
                place.units.extend(new);
            }
            continue;
        }
        places.push(Place {
            address,
            units,
            pace: asked,
        });
    }
    SunSpecConfig {
        places,
        site: house::site(home),
        language: house::language(home),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type Read = (Option<SunSpecConfig>, Vec<String>);

    fn read(section: &str) -> std::io::Result<Read> {
        let mut reading = home_with(&format!("sunspec: {section}\n"))?;
        let home = HomeSettings {
            place: cave_home_automation::place::Place::new(52.5, 13.4, 0.0).ok(),
            ..HomeSettings::default()
        };
        let settings = Inverters::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    /// Address, units, and seconds between the questions.
    fn shown(config: &SunSpecConfig) -> Vec<(String, Vec<u8>, Duration)> {
        let places = config.places.iter();
        let shown = places.map(|place| {
            let address = place.address.to_string();
            (address, place.units.clone(), place.pace.poll)
        });
        shown.collect()
    }

    #[test]
    fn one_inverter_or_several() -> TestResult {
        let ten = Duration::from_secs(10);
        for (section, expected) in [
            (
                "{host: 192.0.2.10}",
                vec![("192.0.2.10:502".to_owned(), vec![1], ten)],
            ),
            (
                "[{host: a.example.org, port: 1502, units: [1, 240]}, {host: 192.0.2.11, units: \
                 3, scan_interval: 5}, {host: \"192.0.2.12:503\"}]",
                vec![
                    ("a.example.org:1502".to_owned(), vec![1, 240], ten),
                    ("192.0.2.11:502".to_owned(), vec![3], Duration::from_secs(5)),
                    ("192.0.2.12:503".to_owned(), vec![1], ten),
                ],
            ),
            // Many inverters take one connection only.
            (
                "[{host: 192.0.2.10}, {host: 192.0.2.10, units: [240, 1]}]",
                vec![("192.0.2.10:502".to_owned(), vec![1, 240], ten)],
            ),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(told, [""; 0], "{section}");
            let settings = settings.ok_or("no inverter")?;
            assert_eq!(shown(&settings), expected);
            assert!(settings.site.is_some());
        }
        let (settings, told) = read("[]")?;
        assert!(settings.is_none());
        assert_eq!(told, [""; 0]);
        Ok(())
    }

    #[test]
    fn the_finder_hears_which_inverters_are_there() -> TestResult {
        let section =
            "[{host: 192.0.2.10, port: 1502}, {host: Roof.local}, {host: \"[2001:db8::1]\"}]";
        let (settings, _) = read(section)?;
        let known = Inverters::known(&settings.ok_or("no inverter")?, Path::new("/"));
        let kind = Some(Kind::SolarInverter);
        let at = |address: &str| address.parse().into_iter().collect();
        let expected = [
            Known {
                kind,
                addresses: at("192.0.2.10"),
                ..Known::default()
            },
            Known {
                kind,
                id: Some("roof.local".to_owned()),
                ..Known::default()
            },
            Known {
                kind,
                addresses: at("2001:db8::1"),
                ..Known::default()
            },
        ];
        assert_eq!(known, expected);
        Ok(())
    }

    /// Nobody reads a password in the log that stood in an address.
    #[test]
    fn what_is_wrong_is_told_with_its_line() -> TestResult {
        for (section, expected) in [
            (
                "",
                "line 1: `host` is missing: the address of the device; if there is none any more, \
                 take `sunspec:` out",
            ),
            (
                "{port: 502}",
                "line 1: `host` is missing: the address of the device",
            ),
            (
                "{host: \"http://me:secret@192.0.2.10\"}",
                "line 1: `host` is the address alone, such as `192.0.2.10`, without a name and a \
                 password",
            ),
            (
                "{host: \"https://192.0.2.10/page\"}",
                "line 1: `host` needs the address of a device in your home, such as `192.0.2.10`",
            ),
            (
                "{host: \"192.0.2.10:503\", port: 502}",
                "line 1: `host` has another port behind it than the one in `port`",
            ),
            (
                "{host: 192.0.2.10, units: [300]}",
                "line 1: `units` needs a whole number from 1 to 247, not `300`",
            ),
            (
                "{host: 192.0.2.10, units: []}",
                "line 1: `units` needs the number of the device, which is `1` for most",
            ),
            (
                "[{host: 192.0.2.10}, {host: 192.0.2.10, units: 240, scan_interval: 5}]",
                "line 1: this address stands in configuration.yaml, line 1 already, with another \
                 `scan_interval`",
            ),
            (
                "\n  host:192.0.2.10",
                "line 2: an inverter needs fields with a name, a colon and a space, such as \
                 `host: 192.0.2.10`",
            ),
            (
                "{host: 192.0.2.10, scan_interval: 0}",
                "line 1: `scan_interval` needs a whole number from 1 to 3600, not `0`",
            ),
        ] {
            let (settings, told) = read(section)?;
            assert!(settings.is_none(), "{section}");
            assert_eq!(told.first().map(String::as_str), Some(expected));
            assert!(!told.concat().contains("secret"), "{told:?}");
        }
        Ok(())
    }
}

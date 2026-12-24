// SPDX-License-Identifier: Apache-2.0
//! `opendtu:`: microinverters behind an `OpenDTU`. It is no part of Home
//! Assistant 2026.5.2; the fields are named as in its other parts.

use super::house::{self, Addresses};
use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_solar_hoymiles::home::{OpenDtu, OpenDtuConfig};
use std::future::{Future, ready};

/// The usual port of a page.
const PORT: u16 = 80;

pub struct Microinverters;

impl Adapter for Microinverters {
    const NAME: &'static str = "your inverters behind OpenDTU";
    type Settings = Vec<OpenDtuConfig>;
    type Running = Vec<OpenDtu>;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Vec<OpenDtuConfig>> {
        let configs = reading.section("opendtu", |section| Some(settings(section, home)))?;
        (!configs.is_empty()).then_some(configs)
    }

    fn start(
        settings: &Vec<OpenDtuConfig>,
        with: &With,
    ) -> impl Future<Output = Result<Vec<OpenDtu>, NotNow>> + Send {
        for config in settings {
            let line = format!("your home asks OpenDTU at {}", config.address);
            log_line(&with.hiding.without_secrets(&line));
        }
        let started = settings
            .iter()
            .map(|config| OpenDtu::start(config.clone(), &with.home))
            .collect::<Result<_, _>>();
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    async fn stop(running: Vec<OpenDtu>) {
        for one in running {
            one.stop().await;
        }
    }
}

fn settings(section: &Section<'_>, home: &HomeSettings) -> Vec<OpenDtuConfig> {
    let mut configs = Vec::new();
    let mut addresses = Addresses::default();
    for node in house::devices(section, "opendtu") {
        let Some(block) = house::block(node, "an OpenDTU", section.found) else {
            continue;
        };
        let address = house::address(&block, PORT, section.found);
        let password = block.field("password").and_then(|field| {
            let password = field.value.to_text().ok();
            if password.is_none() {
                let what = "`password` needs the password of OpenDTU";
                section.found.problem(&field.place, what);
            }
            password.map(str::to_owned)
        });
        let pace = house::pace(&block);
        block.finish();
        let Some(address) = address else { continue };
        if addresses.has(&address, pace, &node.place, false, section.found) {
            continue;
        }
        configs.push(OpenDtuConfig {
            password,
            site: house::site(home),
            language: house::language(home),
            pace,
            ..OpenDtuConfig::at(address)
        });
    }
    configs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_automation::place::Place;
    use cave_home_energy::Lang;
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type Read = (Option<Vec<OpenDtuConfig>>, Vec<String>);

    fn read(section: &str) -> std::io::Result<Read> {
        let mut reading = home_with(&format!("opendtu: {section}\n"))?;
        let home = HomeSettings {
            place: Place::new(52.5, 13.4, 0.0).ok(),
            language: Some("tr".to_owned()),
            ..HomeSettings::default()
        };
        let settings = Microinverters::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    #[test]
    fn with_a_password_or_without() -> TestResult {
        let (settings, told) = read(
            "[{host: 192.0.2.10}, {host: 192.0.2.11, port: 8080, password: 4711, scan_interval: 5}]",
        )?;
        assert_eq!(told, [""; 0]);
        let settings = settings.ok_or("no OpenDTU")?;
        let shown: Vec<_> = settings
            .iter()
            .map(|config| (config.address.to_string(), config.password.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                ("192.0.2.10:80".to_owned(), None),
                ("192.0.2.11:8080".to_owned(), Some("4711")),
            ]
        );
        for (config, seconds) in settings.iter().zip([10, 5]) {
            assert_eq!(config.pace.poll, Duration::from_secs(seconds));
            assert_eq!(config.language, Lang::Tr);
            assert!(config.site.is_some());
        }
        Ok(())
    }

    #[test]
    fn an_address_that_stands_there_twice_is_told() -> TestResult {
        let (settings, told) = read(
            "\n  - host: 192.0.2.12\n  - host: 192.0.2.13\n  - host: 192.0.2.12\n    port: 80",
        )?;
        assert!(settings.is_none());
        let expected = "line 4: this address stands in configuration.yaml, line 2 already";
        assert_eq!(told, [expected]);
        Ok(())
    }

    #[test]
    fn a_section_that_says_nothing_misses_the_address() -> TestResult {
        let (settings, told) = read("")?;
        assert!(settings.is_none());
        let expected = "line 1: `host` is missing: the address of the device; if there is none \
                        any more, take `opendtu:` out";
        assert_eq!(told, [expected]);
        assert_eq!(read("[]")?.1, [""; 0]);
        Ok(())
    }

    /// Whatever is wrong, nobody reads the password.
    #[test]
    fn a_password_is_in_no_message() -> TestResult {
        for section in [
            "{password: hunter-2}",
            "{host: \"admin:hunter-2@192.0.2.10\"}",
            "{host: 192.0.2.10, password: [hunter-2]}",
            "{host: 192.0.2.10, password: {hunter-2: 1}}",
            "{host: 192.0.2.10, password: }",
            "{host: 192.0.2.10, password:hunter-2}",
            // Without the space it is one text for all of it.
            "\n  host:192.0.2.12\n  password:hunter-2",
            "\n  - host:192.0.2.12\n    password:hunter-2",
            "\n  host: 192.0.2.12\n  password:hunter-2",
            "\n  password:hunter-2",
        ] {
            let (settings, told) = read(section)?;
            assert!(settings.is_none(), "{section}");
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].starts_with("line "), "{told:?}");
            assert!(!told.concat().contains("hunter"), "{told:?}");
        }
        Ok(())
    }
}

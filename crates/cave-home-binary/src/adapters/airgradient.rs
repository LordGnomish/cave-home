// SPDX-License-Identifier: Apache-2.0
//! `airgradient:`: monitors for the air of `AirGradient`, one or several in a list.
//! The fields are those that Home Assistant asks for in its dialogue and has in its
//! other parts. What a person writes stands in `docs/devices/air.md`.

use super::house::{self, Addresses};
use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_air_quality::airgradient::{EVERY, Monitor, MonitorConfig};
use cave_home_configuration::Expected;
use cave_home_energy::Pace;
use cave_home_finder::{Kind, Known};
use std::future::{Future, ready};
use std::path::Path;

/// The usual port of a page.
const PORT: u16 = 80;

pub struct AirMonitors;

impl Adapter for AirMonitors {
    const NAME: &'static str = "your monitors for the air";
    type Settings = Vec<MonitorConfig>;
    type Running = Vec<Monitor>;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Vec<MonitorConfig>> {
        let configs = reading.section("airgradient", |section| Some(settings(section, home)))?;
        (!configs.is_empty()).then_some(configs)
    }

    fn start(
        settings: &Vec<MonitorConfig>,
        with: &With,
    ) -> impl Future<Output = Result<Vec<Monitor>, NotNow>> + Send {
        for config in settings {
            let line = format!(
                "your home asks the monitor for the air at {}",
                config.address
            );
            log_line(&with.hiding.without_secrets(&line));
        }
        let started = settings
            .iter()
            .map(|config| Monitor::start(config.clone(), &with.home))
            .collect::<Result<_, _>>();
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    /// The ones in the settings, also while one of them is away.
    fn known(settings: &Vec<MonitorConfig>, _: &Path) -> Vec<Known> {
        let hosts = settings.iter().map(|config| config.address.host());
        hosts
            .map(|host| house::known(Kind::AirMonitor, host))
            .collect()
    }

    async fn stop(running: Vec<Monitor>) {
        for one in running {
            one.stop().await;
        }
    }
}

fn settings(section: &Section<'_>, home: &HomeSettings) -> Vec<MonitorConfig> {
    let mut configs = Vec::new();
    let mut addresses = Addresses::default();
    for node in house::devices(section, "airgradient") {
        let Some(block) = house::block(node, "a monitor for the air", section.found) else {
            continue;
        };
        let address = house::address(&block, PORT, section.found);
        let name = block.take("name", |node| {
            let name = node.to_text()?.trim();
            (!name.is_empty())
                .then(|| name.to_owned())
                .ok_or(Expected::Text)
        });
        let mut pace = house::pace(&block);
        if block.field("scan_interval").is_none() {
            pace = Pace {
                poll: EVERY,
                ..pace
            };
        }
        block.finish();
        let Some(address) = address else { continue };
        if addresses.has(&address, pace, &node.place, false, section.found) {
            continue;
        }
        configs.push(MonitorConfig {
            name,
            language: house::language(home),
            pace,
            ..MonitorConfig::at(address)
        });
    }
    configs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_energy::Lang;
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type Read = (Option<Vec<MonitorConfig>>, Vec<String>);

    fn read(text: &str) -> std::io::Result<Read> {
        let mut reading = home_with(text)?;
        let home = HomeSettings {
            language: Some("de-AT".to_owned()),
            ..HomeSettings::default()
        };
        let settings = AirMonitors::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    #[test]
    fn there_is_one_monitor_or_several() -> TestResult {
        let (settings, told) = read(
            "airgradient:\n  - host: 192.0.2.50\n    name: \" Bedroom \"\n  - host: \
             192.0.2.51\n    port: 8080\n    scan_interval: 10\n\
             airgradient 02005e005301: {host: 192.0.2.52}\n",
        )?;
        assert_eq!(told, [""; 0]);
        let settings = settings.ok_or("no monitor")?;
        let shown: Vec<_> = settings
            .iter()
            .map(|config| {
                let (name, poll) = (config.name.as_deref(), config.pace.poll);
                assert_eq!(config.language, Lang::De);
                (config.address.to_string(), name, poll)
            })
            .collect();
        let seconds = Duration::from_secs;
        assert_eq!(
            shown,
            [
                ("192.0.2.50:80".to_owned(), Some("Bedroom"), seconds(60)),
                ("192.0.2.51:8080".to_owned(), None, seconds(10)),
                ("192.0.2.52:80".to_owned(), None, seconds(60)),
            ]
        );
        let known = AirMonitors::known(&settings, Path::new(""));
        assert_eq!(known.len(), 3);
        assert_eq!(known[1], house::known(Kind::AirMonitor, "192.0.2.51"));
        Ok(())
    }

    #[test]
    fn a_mistake_is_a_sentence() -> TestResult {
        for (text, expected) in [
            (
                "airgradient:\n",
                "line 1: `host` is missing: the address of the device; if there is none any \
                 more, take `airgradient:` out",
            ),
            (
                "airgradient:\n  name: Bedroom\n",
                "line 2: `host` is missing: the address of the device",
            ),
            (
                "airgradient:\n  host: 192.0.2.50\n  name: \" \"\n",
                "line 3: `name` needs a text",
            ),
            (
                "airgradient:\n  - host: 192.0.2.50\n  - host: 192.0.2.50\n    port: 80\n",
                "line 3: this address stands in configuration.yaml, line 2 already",
            ),
        ] {
            let (settings, told) = read(text)?;
            assert!(settings.is_none(), "{text}");
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].starts_with(expected), "{told:?}");
        }
        assert_eq!(read("airgradient: []\n")?, (None, vec![]));
        Ok(())
    }
}

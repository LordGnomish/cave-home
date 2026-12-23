// SPDX-License-Identifier: Apache-2.0
//! `evcc:`: a running evcc, with its wallboxes and meters. evcc is no part of
//! Home Assistant 2026.5.2; `host` and `port` are named as in its other parts.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_solar_evcc::home::{Evcc, EvccConfig, PORT};
use std::future::{Future, ready};

pub struct Wallboxes;

impl Adapter for Wallboxes {
    const NAME: &'static str = "evcc with your wallboxes";
    type Settings = EvccConfig;
    type Running = Evcc;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<EvccConfig> {
        reading.section("evcc", |section| settings(section, home))
    }

    fn start(
        settings: &EvccConfig,
        with: &With,
    ) -> impl Future<Output = Result<Evcc, NotNow>> + Send {
        let line = format!("your home listens to evcc at {}", settings.address);
        log_line(&with.hiding.without_secrets(&line));
        let started = Evcc::start(settings.clone(), &with.home);
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    async fn stop(running: Evcc) {
        running.stop().await;
    }
}

fn settings(section: &Section<'_>, home: &HomeSettings) -> Option<EvccConfig> {
    let node = section.one()?;
    if house::has_nothing(node, "evcc", section.found) {
        return None;
    }
    let block = house::block(node, "evcc", section.found)?;
    let address = house::address(&block, PORT, section.found);
    block.finish();
    Some(EvccConfig {
        language: house::language(home),
        ..EvccConfig::at(address?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_energy::Lang;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(section: &str) -> std::io::Result<(Option<EvccConfig>, Vec<String>)> {
        let mut reading = home_with(&format!("evcc: {section}\n"))?;
        let home = HomeSettings {
            language: Some("tr".to_owned()),
            ..HomeSettings::default()
        };
        let settings = Wallboxes::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    #[test]
    fn evcc_is_at_its_usual_port_or_another_one() -> TestResult {
        for (section, expected) in [
            ("{host: 192.0.2.10}", "192.0.2.10:7070"),
            ("{host: evcc.example.org, port: 80}", "evcc.example.org:80"),
        ] {
            let (settings, told) = read(section)?;
            let settings = settings.ok_or("no evcc")?;
            assert_eq!(settings.address.to_string(), expected);
            assert_eq!(settings.language, Lang::Tr);
            assert_eq!(settings.id, "evcc");
            assert_eq!(told, [""; 0]);
        }
        Ok(())
    }

    #[test]
    fn there_is_one_evcc_with_an_address() -> TestResult {
        for (section, expected) in [
            (
                "",
                "line 1: `host` is missing: the address of the device; if there is none any more, \
                 take `evcc:` out",
            ),
            (
                "{port: 80}",
                "line 1: `host` is missing: the address of the device",
            ),
            (
                "{host: 192.0.2.10, prot: 80}",
                "line 1: `prot` is not a field of evcc; did you mean `port`?",
            ),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings, None, "{section}");
            assert_eq!(told, [expected]);
        }
        Ok(())
    }
}

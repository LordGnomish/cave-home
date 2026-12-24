// SPDX-License-Identifier: Apache-2.0
//! `wled:`: light strips with WLED, a list of their addresses. There is nothing
//! else to write: a strip says itself what it is called, which parts it has and
//! what it can show.
//!
//! Home Assistant has no such section. It asks for the address in a dialogue
//! (<https://www.home-assistant.io/integrations/wled/>).

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::Value;
use cave_home_finder::{Kind, Known};
use cave_home_lighting_wled::Lang;
use cave_home_lighting_wled::home::{Address, Wled, WledConfig};
use std::future::{Future, ready};
use std::path::Path;
use std::slice;

pub struct LightStrips;

impl Adapter for LightStrips {
    const NAME: &'static str = "your light strips";
    type Settings = WledConfig;
    type Running = Wled;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<WledConfig> {
        let devices = reading.section("wled", |section| Some(addresses(section)))?;
        (!devices.is_empty()).then(|| WledConfig {
            devices,
            language: language_of(home),
            ..WledConfig::default()
        })
    }

    fn start(
        settings: &WledConfig,
        with: &With,
    ) -> impl Future<Output = Result<Wled, NotNow>> + Send {
        // One that does not answer is told by the adapter, and comes later.
        log_line("your home connects to your light strips");
        let started = Wled::start(settings.clone(), &with.home);
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    /// The ones in the settings, also while one of them is away.
    fn known(settings: &WledConfig, _: &Path) -> Vec<Known> {
        // One behind a name is known as soon as it has answered.
        let addresses = settings.devices.iter();
        let addresses = addresses.filter_map(|strip| strip.host().parse().ok());
        let known = addresses.map(|address| Known {
            kind: Some(Kind::Wled),
            addresses: vec![address],
            ..Known::default()
        });
        known.collect()
    }

    async fn stop(running: Wled) {
        running.stop().await;
    }
}

/// The addresses in the section. What is none is told, and then the section does
/// not count.
fn addresses(section: &Section<'_>) -> Vec<Address> {
    let expected = "the address of a light strip, such as `192.0.2.30`";
    let nodes = section.nodes.iter();
    let items = nodes.flat_map(|node| match node.value {
        // The name of the section alone is no list without anything in it.
        Value::Nothing => slice::from_ref(*node),
        _ => node.items(),
    });
    let found = section.found;
    let read = |item| found.value("wled", item, |item| item.to_parsed(expected));
    items.filter_map(read).collect()
}

/// The language of the names that the entities of a strip get.
fn language_of(home: &HomeSettings) -> Lang {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "de" => Lang::De,
        "tr" => Lang::Tr,
        _ => Lang::En,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_finder::{Found, Language, Notice, Place, Standing, Step};
    use std::collections::BTreeMap;
    use std::net::IpAddr;

    /// The addresses in a file with this `text`, and what there is to say about it.
    fn read(text: &str) -> std::io::Result<(Vec<String>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = LightStrips::read(&mut reading, &HomeSettings::default());
        let devices = settings
            .map(|settings| settings.devices)
            .unwrap_or_default();
        let devices = devices.iter().map(ToString::to_string).collect();
        Ok((devices, told(reading)))
    }

    #[test]
    fn a_strip_needs_its_address_and_nothing_else() -> std::io::Result<()> {
        for (text, expected) in [
            ("wled: 192.0.2.30\n", vec!["192.0.2.30"]),
            (
                "wled:\n  - 192.0.2.30\n  - http://192.0.2.31/\n  - Shelf.example.net:8080\n",
                vec!["192.0.2.30", "http://192.0.2.31/", "Shelf.example.net:8080"],
            ),
            (
                "wled hall: 192.0.2.30\nwled kitchen: [192.0.2.31]\n",
                vec!["192.0.2.30", "192.0.2.31"],
            ),
            ("wled: []\n", vec![]),
        ] {
            let (devices, told) = read(text)?;
            assert_eq!(devices, expected, "{text}");
            assert_eq!(told, [""; 0], "{text}");
        }
        // Where there is none, nothing is started.
        let mut reading = home_with("wled: []\n")?;
        assert!(LightStrips::read(&mut reading, &HomeSettings::default()).is_none());
        Ok(())
    }

    #[test]
    fn what_is_no_address_is_told_with_its_place() -> std::io::Result<()> {
        let (devices, told) = read(
            "wled:\n  - 192.0.2.30\n  - 192.0.2.31/json\n  - host: 192.0.2.32\n  -\n\
             wled hall:\n",
        )?;
        assert_eq!(devices, [""; 0]);
        let needs = "needs the address of a light strip, such as `192.0.2.30`";
        assert_eq!(
            told,
            [
                format!("line 3: `wled` {needs}, not `192.0.2.31/json`"),
                format!("line 4: `wled` {needs}, not a block of fields"),
                format!("line 5: there is nothing behind `wled`; it {needs}"),
                format!("line 6: there is nothing behind `wled`; it {needs}"),
            ]
        );
        Ok(())
    }

    /// The home gives somebody this line when it has found a strip.
    #[test]
    fn what_was_found_can_be_written_down_as_it_is_said() -> std::io::Result<()> {
        let strip = |port: u16| Found {
            id: "wled:02005eaa0001".to_owned(),
            kind: Kind::Wled,
            name: Some("Shelf".to_owned()),
            model: None,
            unique_id: "02005eaa0001".to_owned(),
            place: Place::Network(vec![([192, 0, 2, 30], port).into()]),
            details: BTreeMap::new(),
            also: Vec::new(),
            standing: Standing::New,
            is_here: true,
        };
        for (port, expected) in [(80, "192.0.2.30"), (8080, "192.0.2.30:8080")] {
            let step = Notice::of(&strip(port), Language::English, "").step;
            let Step::Line(line) = step else {
                return Err(std::io::Error::other(format!("{step:?}")));
            };
            let (devices, told) = read(&line)?;
            assert_eq!((devices, told), (vec![expected.to_owned()], Vec::new()));
        }
        Ok(())
    }

    #[test]
    fn a_strip_in_the_settings_is_nothing_new() -> std::io::Result<()> {
        let text = "wled: [192.0.2.30, shelf.example.net, \"http://192.0.2.31/\"]\n";
        let settings = LightStrips::read(&mut home_with(text)?, &HomeSettings::default());
        let known = settings.map(|settings| LightStrips::known(&settings, Path::new("")));
        let expected = [[192, 0, 2, 30], [192, 0, 2, 31]].map(|address| Known {
            kind: Some(Kind::Wled),
            addresses: vec![IpAddr::from(address)],
            ..Known::default()
        });
        assert_eq!(known, Some(expected.to_vec()));
        Ok(())
    }

    #[test]
    fn the_names_are_in_the_language_of_the_home() -> std::io::Result<()> {
        for (language, expected) in [
            (None, Lang::En),
            (Some("de-AT"), Lang::De),
            (Some("TR"), Lang::Tr),
            (Some("den"), Lang::En),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let read = LightStrips::read(&mut home_with("wled: 192.0.2.30\n")?, &home);
            assert_eq!(
                read.map(|read| read.language),
                Some(expected),
                "{language:?}"
            );
        }
        Ok(())
    }
}

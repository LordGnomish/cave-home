// SPDX-License-Identifier: Apache-2.0
//! `valetudo:`: robot vacuums with Valetudo. One that talks to the devices' port
//! of the home needs no section. The others stand there with their address, and
//! with the name and the password of their page if it asks for them.
//!
//! Home Assistant has no section for them. The fields are called as in other
//! sections there: `host`, `username`, `password`.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_configuration::{Expected, Findings, Node, Value};
use cave_home_core::util::slugify;
use cave_home_finder::{Kind, Known};
use cave_home_vacuum::Lang;
use cave_home_vacuum::valetudo::{
    Address, RobotConfig, RoomNames, SignIn, VacuumConfig, VacuumError, Vacuums,
};
use std::path::Path;

pub struct Robots;

impl Adapter for Robots {
    const NAME: &'static str = "your robot vacuums";
    type Settings = VacuumConfig;
    type Running = Vacuums;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<VacuumConfig> {
        let settings = reading.section("valetudo", settings).unwrap_or_default();
        let language = home.language.as_deref().unwrap_or_default();
        let language = language.split(['-', '_']).next().unwrap_or_default();
        Some(VacuumConfig {
            language: match language.to_ascii_lowercase().as_str() {
                "de" => Lang::De,
                "tr" => Lang::Tr,
                _ => Lang::En,
            },
            ..settings
        })
    }

    async fn start(settings: &VacuumConfig, with: &With) -> Result<Vacuums, NotNow> {
        // Without a port for devices there are still those with an address.
        let broker = match &with.devices {
            Some(devices) => {
                let client = devices.client("valetudo").await;
                Some(client.map_err(|error| NotNow::Later(Some(error.to_string())))?)
            }
            None => None,
        };
        let started = Vacuums::start(settings.clone(), &with.home, broker);
        started.map_err(|error| match error {
            VacuumError::Connect(_) => NotNow::Later(Some(error.to_string())),
            _ => NotNow::Never(error.to_string()),
        })
    }

    /// Those that have signed in are known by their name
    /// (`super::finder`).
    fn known(settings: &VacuumConfig, _: &Path) -> Vec<Known> {
        let known = settings.robots.iter().map(|robot| {
            let address = robot.address.to_string();
            let is_port = |(_, port): &(&str, &str)| port.parse::<u16>().is_ok();
            let host = address.rsplit_once(':').filter(is_port);
            house::known(Kind::RobotVacuum, host.map_or(&address, |(host, _)| host))
        });
        known.collect()
    }

    async fn stop(vacuums: Vacuums) {
        vacuums.stop().await;
    }
}

fn settings(section: &Section<'_>) -> Option<VacuumConfig> {
    let block = section.one()?.block("your robot vacuums", section.found)?;
    let robots = block.field("robots").into_iter();
    let robots = robots.flat_map(|field| field.value.items());
    let robots = robots.filter_map(|node| robot(node, section.found));
    let robots: Vec<RobotConfig> = robots.collect();
    let rooms = block.field("rooms").map(|field| &field.value);
    let rooms = rooms.map(|node| rooms_of(node, section.found));
    let topic = block.take("topic_prefix", |node| {
        let topic = node.to_text()?.trim().trim_end_matches('/');
        let is_one = topic.split('/').all(|word| !word.is_empty()) && !topic.contains(['+', '#']);
        let expected = Expected::Said("the topic prefix that Valetudo shows, such as `valetudo`");
        is_one.then(|| topic.to_owned()).ok_or(expected)
    });
    block.finish();
    let usual = VacuumConfig::default();
    Some(VacuumConfig {
        robots,
        rooms: rooms.unwrap_or_default(),
        topic: topic.unwrap_or(usual.topic),
        language: usual.language,
    })
}

fn robot(node: &Node, found: &Findings) -> Option<RobotConfig> {
    let block = node.block("a robot vacuum", found)?;
    let host = block.field("host").map(|field| &field.value);
    if let Some(host) = host.filter(|host| host.to_text().is_ok_and(|text| text.contains('@'))) {
        // What stands there can be a password, so it is not repeated.
        let what = "`host` is only the address of a robot vacuum; a name and a password belong \
                    in `username` and `password`";
        found.problem(&host.place, what);
        return None;
    }
    let address = block.needed("host", |node| {
        let expected = Expected::Said("an address such as `192.0.2.30`");
        Address::parse(node.to_text()?).map_err(|_| expected)
    });
    let text = |node: &Node| node.to_text().map(str::to_owned);
    let name = block.take("username", text);
    let password = block.take("password", text);
    let has_one = block.field("username").is_some() != block.field("password").is_some();
    if has_one {
        let what = "the page of a robot vacuum asks for `username` and `password`, or for neither";
        found.problem(block.place(), what);
    }
    block.finish();
    let sign_in = name.zip(password);
    Some(RobotConfig {
        address: address?,
        sign_in: sign_in.map(|(name, password)| SignIn { name, password }),
    })
}

/// Which rooms on the maps of the robots belong to a room of the home.
fn rooms_of(node: &Node, found: &Findings) -> RoomNames {
    let expected = || {
        Expected::Said("rooms of your home, each with its rooms on the map, as in `kitchen: Küche`")
    };
    let Value::Fields(fields) = &node.value else {
        found.value("rooms", node, |_| Err::<(), _>(expected()));
        return RoomNames::new();
    };
    let rooms = fields.iter().filter_map(|field| {
        let names = field.value.items().iter().map(|node| {
            found.value("rooms", node, |node| {
                let name = node.to_text()?.trim();
                (!name.is_empty())
                    .then(|| name.to_owned())
                    .ok_or_else(expected)
            })
        });
        // Whoever writes `Kitchen` means the room `kitchen`.
        Some((slugify(&field.name), names.collect::<Option<Vec<_>>>()?))
    });
    rooms.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(VacuumConfig, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Robots::read(&mut reading, &HomeSettings::default());
        Ok((settings.unwrap_or_default(), told(reading)))
    }

    #[test]
    fn a_home_without_a_section_has_those_that_connect_to_it() -> TestResult {
        assert_eq!(read("")?, (VacuumConfig::default(), vec![]));
        assert_eq!(read("valetudo:\n")?, (VacuumConfig::default(), vec![]));
        let home = HomeSettings {
            language: Some("de-CH".to_owned()),
            ..HomeSettings::default()
        };
        let settings = Robots::read(&mut home_with("")?, &home);
        assert_eq!(settings.map(|settings| settings.language), Some(Lang::De));
        Ok(())
    }

    #[test]
    fn the_finder_hears_which_robots_have_an_address() -> TestResult {
        let text = "valetudo:\n  robots:\n    - host: 192.0.2.30\n    - host: 192.0.2.31:8080\n    \
                    - host: robot.example.org:8080\n    - host: \"[2001:db8::1]:81\"\n";
        let known = Robots::known(&read(text)?.0, Path::new("/"));
        let kind = Some(Kind::RobotVacuum);
        let at = |address: &str| Known {
            kind,
            addresses: address.parse().into_iter().collect(),
            ..Known::default()
        };
        let named = Known {
            kind,
            id: Some("robot.example.org".to_owned()),
            ..Known::default()
        };
        let expected = [at("192.0.2.30"), at("192.0.2.31"), named, at("2001:db8::1")];
        assert_eq!(known, expected);
        Ok(())
    }

    #[test]
    fn robots_with_an_address() -> TestResult {
        let text = "\
valetudo:
  robots:
    - host: 192.0.2.30
    - host: robot.example.org:8080
      username: robbie
      password: 1234
  topic_prefix: home/robots/
  rooms:
    Upstairs: [Bath, 17]
    kitchen: K\u{fc}che
";
        let (settings, told) = read(text)?;
        assert_eq!(told, <[&str; 0]>::default());
        let expected = VacuumConfig {
            robots: vec![
                RobotConfig {
                    address: Address::parse("192.0.2.30")?,
                    sign_in: None,
                },
                RobotConfig {
                    address: Address::parse("robot.example.org:8080")?,
                    sign_in: Some(SignIn {
                        name: "robbie".to_owned(),
                        password: "1234".to_owned(),
                    }),
                },
            ],
            topic: "home/robots".to_owned(),
            rooms: RoomNames::from([
                (
                    "upstairs".to_owned(),
                    vec!["Bath".to_owned(), "17".to_owned()],
                ),
                ("kitchen".to_owned(), vec!["K\u{fc}che".to_owned()]),
            ]),
            language: Lang::En,
        };
        assert_eq!(settings, expected);
        Ok(())
    }

    /// The line says what to change, and nothing of a password.
    #[test]
    fn mistakes() -> TestResult {
        for (text, expected) in [
            ("robots: 192.0.2.30", "is expected; it needs fields"),
            (
                "robots: [{host: https://192.0.2.30/x}]",
                "`host` needs an address such as `192.0.2.30`",
            ),
            (
                "robots: [{host: 'robbie:opensesame@192.0.2.30'}]",
                "a name and a password belong in `username` and `password`",
            ),
            (
                "robots: [{username: a, password: b}]",
                "a robot vacuum needs `host`",
            ),
            (
                "robots: [{host: 192.0.2.30, password: opensesame}]",
                "asks for `username` and `password`, or for neither",
            ),
            (
                "robots: [{hosst: 192.0.2.30, host: 192.0.2.30}]",
                "did you mean `host`",
            ),
            ("topic_prefix: a/#", "`topic_prefix` needs the topic prefix"),
            ("rooms: [kitchen]", "`rooms` needs rooms of your home"),
            ("robot: []", "did you mean `robots`"),
        ] {
            let (settings, told) = read(&format!("valetudo:\n  {text}\n"))?;
            assert_eq!(settings, VacuumConfig::default(), "{text}");
            let told = told.join("\n");
            assert!(told.contains(expected), "{text}: {told}");
            assert!(!told.contains("opensesame"), "{told}");
        }
        Ok(())
    }
}

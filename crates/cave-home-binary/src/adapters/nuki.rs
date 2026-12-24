// SPDX-License-Identifier: Apache-2.0
//! Door locks and Openers of Nuki. A lock that signs in to the home itself needs
//! no section: it is a part of the home as soon as it says that it is there.
//!
//! `nuki:` is for the rest: the bridges, the code of the household and the names
//! of its people. Home Assistant asks for a bridge in a dialogue, so the names of
//! the fields are those of that dialogue (`components/nuki/config_flow.py`,
//! release 2026.5.2), as far as it has them.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_configuration::{Block, Expected, Findings, Node, Value};
use cave_home_lock::home::{BRIDGE_PORT, BridgeConfig, NukiConfig, Token, Unlocking};
use cave_home_lock::{Lang, LockCode};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

pub struct Nuki;

/// Everything that can stand in the section.
const FIELDS: [&str; 4] = ["bridges", "listen_port", "code", "people"];

/// What the household has written, and its language.
#[derive(Default)]
pub struct Settings {
    bridges: Vec<BridgeConfig>,
    /// Where the bridges are to call, 0 for a port that is free.
    listen_port: u16,
    unlocking: Unlocking,
    people: BTreeMap<u32, String>,
    language: Lang,
}

impl Adapter for Nuki {
    const NAME: &'static str = "your Nuki locks";
    type Settings = Settings;
    type Running = cave_home_lock::home::Nuki;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Settings> {
        let mut settings = reading.section("nuki", settings).unwrap_or_default();
        // There may be a code that nobody can read. The door is not open to
        // everybody because of that.
        let is_in_doubt = reading.is_misplaced("nuki", &FIELDS)
            || reading.is_in_doubt("nuki")
            || reading.is_as_before("nuki")
            || reading.is_misspelt("nuki");
        if settings.unlocking == Unlocking::Free && is_in_doubt {
            settings.unlocking = Unlocking::Never;
        }
        settings.language = language(home);
        Some(settings)
    }

    async fn start(settings: &Settings, with: &With) -> Result<Self::Running, NotNow> {
        let broker = match &with.devices {
            Some(devices) => {
                let client = devices.client("nuki").await;
                Some(client.map_err(|error| NotNow::Later(Some(error.to_string())))?)
            }
            None if settings.bridges.is_empty() => {
                return Err(NotNow::Never(
                    "this part of your home has no port for devices, and there is no bridge"
                        .to_owned(),
                ));
            }
            None => None,
        };
        let config = NukiConfig {
            broker,
            bridges: settings.bridges.clone(),
            listen: Some((Ipv4Addr::UNSPECIFIED, settings.listen_port).into()),
            unlocking: settings.unlocking.clone(),
            people: settings.people.clone(),
            language: settings.language,
            ..NukiConfig::default()
        };
        let running = Self::Running::start(config, &with.home).await;
        running.map_err(|error| NotNow::Never(error.to_string()))
    }

    async fn stop(running: Self::Running) {
        running.stop().await;
    }
}

fn language(home: &HomeSettings) -> Lang {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "de" => Lang::De,
        "tr" => Lang::Tr,
        _ => Lang::En,
    }
}

fn settings(section: &Section<'_>) -> Option<Settings> {
    let found = section.found;
    let block = section.one()?.block("your Nuki locks", found)?;
    let bridges = block.field("bridges");
    let bridges = bridges.into_iter().flat_map(|field| field.value.items());
    let bridges = bridges.filter_map(|node| bridge(node, found)).collect();
    let settings = Settings {
        bridges,
        listen_port: port(&block, "listen_port").unwrap_or_default(),
        unlocking: code(&block, found).map_or(Unlocking::Free, Unlocking::WithCode),
        people: people(&block, found),
        language: Lang::default(),
    };
    block.finish();
    Some(settings)
}

fn bridge(node: &Node, found: &Findings) -> Option<BridgeConfig> {
    let block = node.block("a Nuki bridge", found)?;
    let text = |expected| {
        move |node: &Node| {
            let text = node.to_text()?.trim();
            (!text.is_empty())
                .then(|| text.to_owned())
                .ok_or(Expected::Said(expected))
        }
    };
    let host = block.needed("host", text("the address of your bridge"));
    let port = port(&block, "port").unwrap_or(BRIDGE_PORT);
    let token = block.needed("token", text("the token from the Nuki app"));
    block.finish();
    Some(BridgeConfig {
        host: host?,
        port,
        token: Token::new(token?),
    })
}

fn port(block: &Block<'_>, name: &'static str) -> Option<u16> {
    let port = block.take(name, |node| node.to_whole(1..=65_535))?;
    u16::try_from(port).ok()
}

/// The code of the household. What is wrong with it is told without it.
fn code(block: &Block<'_>, found: &Findings) -> Option<LockCode> {
    let field = block.field("code")?;
    let code = field.value.to_text().unwrap_or_default().trim();
    let code = LockCode::parse(code).ok();
    if code.is_none() {
        let what = "`code` of your Nuki locks needs 4 to 12 digits";
        found.problem(&field.place, what);
    }
    code
}

/// The names of people, by the number a lock has for each of them.
fn people(block: &Block<'_>, found: &Findings) -> BTreeMap<u32, String> {
    let mut people = BTreeMap::new();
    let Some(field) = block.field("people") else {
        return people;
    };
    let fields = match &field.value.value {
        Value::Fields(fields) => fields.as_slice(),
        Value::Nothing => &[],
        _ => {
            let what = "`people` of your Nuki locks needs a name for each number, as in `40001: \
                        Ada`";
            found.problem(&field.place, what);
            return people;
        }
    };
    for person in fields {
        let Ok(number) = person.name.trim().parse() else {
            let what = format!(
                "`{}` is no number that a lock has for somebody; it is in the attribute \
                 `last_action_user` when they have used the lock",
                person.name
            );
            found.problem(&person.place, what);
            continue;
        };
        let name = found.value(&person.name, &person.value, |node| {
            let name = node.to_text()?.trim();
            let expected = Expected::Said("a name");
            (!name.is_empty()).then(|| name.to_owned()).ok_or(expected)
        });
        people.extend(name.map(|name| (number, name)));
    }
    people
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use std::fs;
    use std::path::PathBuf;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str, home: &HomeSettings) -> std::io::Result<(Settings, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Nuki::read(&mut reading, home).unwrap_or_default();
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_home_without_a_section_listens_to_locks_all_the_same() -> TestResult {
        let mut reading = home_with("")?;
        assert!(Nuki::read(&mut reading, &HomeSettings::default()).is_some());
        assert_eq!(told(reading), [""; 0]);
        Ok(())
    }

    #[test]
    fn what_the_household_has_written_is_read() -> TestResult {
        let text = "nuki:\n  bridges:\n    - {host: 192.0.2.30, token: a1b2c3}\n    - {host: \
                    nuki.example.net, port: 8081, token: \"123456\"}\n  listen_port: 8124\n  code: \
                    0815\n  people: {40001: Ada, 40002: Can}\n";
        let home = HomeSettings {
            language: Some("tr-TR".to_owned()),
            ..HomeSettings::default()
        };
        let (settings, told) = read(text, &home)?;
        assert_eq!(told, [""; 0]);
        let bridge = |host: &str, port, token: &str| BridgeConfig {
            host: host.to_owned(),
            port,
            token: Token::new(token.to_owned()),
        };
        let expected = [
            bridge("192.0.2.30", 8080, "a1b2c3"),
            bridge("nuki.example.net", 8081, "123456"),
        ];
        assert_eq!(settings.bridges, expected);
        assert_eq!(settings.listen_port, 8124);
        assert_eq!(
            settings.unlocking,
            Unlocking::WithCode(LockCode::parse("0815")?)
        );
        let people = [(40_001, "Ada".to_owned()), (40_002, "Can".to_owned())];
        assert_eq!(settings.people, people.into());
        assert_eq!(settings.language, Lang::Tr);
        Ok(())
    }

    /// A home that starts again and again, while somebody changes its files.
    struct Starts(PathBuf);

    impl Starts {
        fn new(name: &str) -> std::io::Result<Self> {
            let name = format!("cave-home-nuki-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }

        /// Who may unlock the door after a start with these `settings` and
        /// `secrets`. What is all right is kept for the next one.
        fn with(&self, settings: &str, secrets: &str) -> std::io::Result<Unlocking> {
            fs::write(self.0.join("configuration.yaml"), settings)?;
            fs::write(self.0.join("secrets.yaml"), secrets)?;
            let mut reading = Reading::of(&self.0);
            let read = Nuki::read(&mut reading, &HomeSettings::default());
            let copy = reading.finish().to_keep();
            assert_eq!(copy.keep(&self.0, Vec::new()), None);
            Ok(read.unwrap_or_default().unlocking)
        }
    }

    impl Drop for Starts {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const WITH_A_CODE: &str = "nuki:\n  code: !secret front_door\n";
    const SECRETS: &str = "front_door: \"4711\"\n";

    fn the_code() -> Result<Unlocking, cave_home_lock::CodeError> {
        Ok(Unlocking::WithCode(LockCode::parse("4711")?))
    }

    #[test]
    fn a_slip_in_the_file_with_the_code_leaves_nobody_to_unlock() -> TestResult {
        let home = Starts::new("secrets")?;
        assert_eq!(home.with(WITH_A_CODE, SECRETS)?, the_code()?);
        for secrets in [
            "front_door: \"4711\"\n   wrong: [\n",
            "back_door: \"4711\"\n",
        ] {
            let unlocking = home.with(WITH_A_CODE, secrets)?;
            assert_eq!(unlocking, Unlocking::Never, "{secrets}");
        }
        assert_eq!(home.with(WITH_A_CODE, SECRETS)?, the_code()?);
        Ok(())
    }

    #[test]
    fn a_section_with_a_mistake_leaves_nobody_to_unlock() -> TestResult {
        for text in [
            "nuki: {code: 4711, bridges: [{host: 192.0.2.30}]}\n",
            // Nobody knows whether a code would stand in the right one.
            "nuki: {bridges: [{host: 192.0.2.30}]}\n",
            "nuki: !include nuki.yaml\n",
            "nuki:\n  code: !secrets front_door\n",
            "nuki:\n  code: 4711\n  code: 4712\n",
        ] {
            let home = Starts::new("section")?;
            assert_eq!(home.with(text, SECRETS)?, Unlocking::Never, "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_section_whose_name_has_a_slip_leaves_nobody_to_unlock() -> TestResult {
        for name in ["Nuki", "nukki"] {
            let home = Starts::new("name")?;
            let slip = WITH_A_CODE.replace("nuki", name);
            assert_eq!(home.with(&slip, SECRETS)?, Unlocking::Never, "{name}");
            assert_eq!(home.with(WITH_A_CODE, SECRETS)?, the_code()?);
            assert_eq!(home.with(&slip, SECRETS)?, Unlocking::Never, "{name}");
            // The code stands in the one that nobody reads.
            let both = format!("nuki: {{listen_port: 8124}}\n{slip}");
            assert_eq!(home.with(&both, SECRETS)?, Unlocking::Never, "{name}");
        }
        // These are no slips.
        for other in ["hue", "knx"] {
            let home = Starts::new("name")?;
            let text = format!("{other}: {{}}\n");
            assert_eq!(home.with(&text, SECRETS)?, Unlocking::Free, "{other}");
            let text = format!("{text}{WITH_A_CODE}");
            assert_eq!(home.with(&text, SECRETS)?, the_code()?, "{other}");
        }
        Ok(())
    }

    /// Some spaces too few or too many, and nobody reads it any more.
    #[test]
    fn a_code_in_the_wrong_place_leaves_nobody_to_unlock() -> TestResult {
        for text in [
            "nuki:\ncode: !secret front_door\n",
            "nuki:\nbridges: [{host: 192.0.2.30, token: a1b2c3}]\ncode: !secret front_door\n",
            "nuki:\n  listen_port: 8124\ncode: !secret front_door\n",
            "homeassistant:\n  nuki:\n    code: !secret front_door\n",
            "homeassistant:\n  nuki:\n  code: !secret front_door\n",
            "light:\n  nuki:\n    code: !secret front_door\n",
            "nu ki:\n  code: !secret front_door\n",
        ] {
            let home = Starts::new("place")?;
            assert_eq!(home.with(text, SECRETS)?, Unlocking::Never, "{text}");
            assert_eq!(home.with(WITH_A_CODE, SECRETS)?, the_code()?);
            assert_eq!(home.with(text, SECRETS)?, Unlocking::Never, "{text}");
        }
        let text = "nuki:\n  listen_port: 8124\ncode: 4711\nlight:\n  nuki: {}\n";
        let (_, told) = read(text, &HomeSettings::default())?;
        assert_eq!(
            told,
            [
                "line 3: `code` belongs into the section `nuki`; put two spaces in front of it, and in \
                 front of every line below it that belongs to it",
                "line 4: your home does nothing with `light` yet",
                "line 5: `nuki` is a section of its own; it begins at the left margin, without a space \
                 in front of it",
            ]
        );
        Ok(())
    }

    #[test]
    fn a_code_that_is_new_next_to_a_mistake_counts_as_one() -> TestResult {
        let home = Starts::new("new")?;
        let bridge = "nuki:\n  bridges: [{host: 192.0.2.30, token: a1b2c3}]\n";
        assert_eq!(home.with(bridge, SECRETS)?, Unlocking::Free);
        let wrong = "nuki:\n  code: !secret front_door\n  bridges: [{host: 192.0.2.30}]\n";
        assert_eq!(home.with(wrong, SECRETS)?, Unlocking::Never);
        // One from before counts.
        assert_eq!(home.with(WITH_A_CODE, SECRETS)?, the_code()?);
        assert_eq!(home.with(wrong, SECRETS)?, the_code()?);
        Ok(())
    }

    #[test]
    fn a_file_that_nobody_can_read_leaves_nobody_to_unlock() -> TestResult {
        let broken = "nuki:\n  code: !secret front_door\nlight: [\n";
        let home = Starts::new("file")?;
        assert_eq!(home.with(broken, SECRETS)?, Unlocking::Never);
        assert_eq!(home.with(WITH_A_CODE, SECRETS)?, the_code()?);
        assert_eq!(home.with(broken, SECRETS)?, the_code()?);
        assert_eq!(home.with("", SECRETS)?, Unlocking::Free);
        // Nobody can tell that the code is new.
        assert_eq!(home.with("nuki: {}\n", SECRETS)?, Unlocking::Free);
        assert_eq!(home.with(broken, SECRETS)?, Unlocking::Never);
        Ok(())
    }

    #[test]
    fn what_is_wrong_is_told_and_nobody_reads_the_code() -> TestResult {
        let text = "nuki:\n  code: secret99\n  people:\n    Ada: 40001\n    40002: []\n  \
                    bridges:\n    - host: 192.0.2.30\n    - {host: \"\", token: a1b2c3, port: \
                    0}\n  listen: 8124\n";
        let (settings, told) = read(text, &HomeSettings::default())?;
        assert_eq!(settings.bridges, Vec::<BridgeConfig>::new());
        assert_eq!(settings.unlocking, Unlocking::Never);
        let all = told.join("\n");
        for part in [
            "line 2: `code` of your Nuki locks needs 4 to 12 digits",
            "line 4: `Ada` is no number that a lock has for somebody",
            "line 5: `40002` needs a text",
            "line 7: a Nuki bridge needs `token`",
            "`host` needs the address of your bridge",
            "`port` needs",
            "`listen`",
        ] {
            assert!(all.contains(part), "`{part}` is not in:\n{all}");
        }
        assert!(
            !all.contains("secret99") && !all.contains("a1b2c3"),
            "{all}"
        );
        Ok(())
    }
}

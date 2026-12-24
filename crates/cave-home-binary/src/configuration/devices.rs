// SPDX-License-Identifier: Apache-2.0
//! `server` in `mqtt:`: how the devices of the home connect. Home Assistant has
//! nothing like it, because its broker is another program. What it has in `mqtt:`
//! are devices, and this home knows those that introduce themselves; the rest is
//! told.

use super::{Reading, Section};
use cave_home_configuration::{Expected, Node, Value};
use cave_home_tls::Network;

const NAME: &str = "mqtt";
const SERVER: &str = "server";

/// The port for encrypted connections, unless somebody says another one. It is the
/// one registered for that (IANA, `secure-mqtt`).
const ENCRYPTED: u16 = 8883;

/// What somebody has written about the connections of the devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSettings {
    pub encrypted_port: u16,
    pub unencrypted: Unencrypted,
}

/// Which devices can connect without encryption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unencrypted {
    All,
    /// Those with these addresses.
    From(Vec<Network>),
    None,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            encrypted_port: ENCRYPTED,
            unencrypted: Unencrypted::All,
        }
    }
}

impl DeviceSettings {
    /// What the household has written.
    pub fn read(reading: &mut Reading) -> Self {
        let read = reading.section(NAME, |section| Some(from_section(section)));
        read.unwrap_or_default()
    }
}

fn from_section(section: &Section<'_>) -> DeviceSettings {
    let mut settings = DeviceSettings::default();
    let mut servers = Vec::new();
    for node in &section.nodes {
        let Value::Fields(fields) = &node.value else {
            if !matches!(node.value, Value::Nothing) {
                let what = format!("your home does nothing with `{NAME}` yet, but for `{SERVER}`");
                section.found.note(&node.place, what);
            }
            continue;
        };
        for field in fields {
            if field.name == SERVER {
                servers.push(&field.value);
            } else {
                let what = format!("your home does nothing with `{}` yet", field.name);
                section.found.note(&field.place, what);
            }
        }
    }
    let Some(server) = servers.first() else {
        return settings;
    };
    if let Some(second) = servers.get(1) {
        let what = format!("`{SERVER}` can stand here only once");
        section.found.problem(&second.place, what);
    }
    let Some(block) = server.block("the connections of your devices", section.found) else {
        return settings;
    };
    let port = block.take("encrypted_port", |node| node.to_whole(1..=65_535));
    if let Some(port) = port.and_then(|port| u16::try_from(port).ok()) {
        settings.encrypted_port = port;
    }
    if let Some(who) = block.take("unencrypted", unencrypted) {
        settings.unencrypted = who;
    }
    block.finish();
    settings
}

fn unencrypted(node: &Node) -> Result<Unencrypted, Expected> {
    if let Ok(all) = node.to_bool() {
        return Ok(if all {
            Unencrypted::All
        } else {
            Unencrypted::None
        });
    }
    let what = "`true`, `false` or a list of addresses, such as `[192.0.2.30, 192.0.2.64/28]`";
    let networks = node.items().iter().map(|node| node.to_parsed(what));
    let networks = networks.collect::<Result<Vec<Network>, _>>()?;
    if networks.is_empty() {
        return Err(Expected::Said(what));
    }
    Ok(Unencrypted::From(networks))
}

#[cfg(test)]
mod tests {
    use super::super::testing::{home_with, told};
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(section: &str) -> std::io::Result<(DeviceSettings, Vec<String>)> {
        let mut reading = home_with(&format!("mqtt: {section}\n"))?;
        let settings = DeviceSettings::read(&mut reading);
        Ok((settings, told(reading)))
    }

    #[test]
    fn the_household_says_who_can_connect_without_encryption() -> TestResult {
        for (fields, port, unencrypted) in [
            ("", 8883, Unencrypted::All),
            ("unencrypted: true", 8883, Unencrypted::All),
            (
                "unencrypted: false, encrypted_port: 8884",
                8884,
                Unencrypted::None,
            ),
            (
                "unencrypted: [192.0.2.30, 192.0.2.64/28]",
                8883,
                Unencrypted::From(vec!["192.0.2.30".parse()?, "192.0.2.64/28".parse()?]),
            ),
        ] {
            let (settings, told) = read(&format!("{{server: {{{fields}}}}}"))?;
            assert_eq!(told, [""; 0]);
            let expected = DeviceSettings {
                encrypted_port: port,
                unencrypted,
            };
            assert_eq!(settings, expected);
        }
        Ok(())
    }

    /// Somebody who moves from Home Assistant has devices here.
    #[test]
    fn whatever_else_stands_there_is_told_and_harms_nothing() -> TestResult {
        for (section, count) in [
            ("", 0),
            ("[{sensor: {state_topic: a}}]", 1),
            ("{sensor: [], light: []}", 2),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings, DeviceSettings::default());
            assert_eq!(told.len(), count, "{told:?}");
            assert!(told.iter().all(|line| line.contains("does nothing with")));
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_told() -> TestResult {
        for (fields, expected) in [
            (
                "unencrypted: []",
                "`unencrypted` needs `true`, `false` or a list",
            ),
            (
                "unencrypted: [lamp]",
                "`unencrypted` needs `true`, `false` or a list",
            ),
            ("encrypted_port: 0", "`encrypted_port` needs a whole number"),
            ("unencrypte: false", "did you mean `unencrypted`?"),
        ] {
            let (settings, told) = read(&format!("{{server: {{{fields}}}}}"))?;
            assert_eq!(settings, DeviceSettings::default());
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].contains(expected), "{told:?}");
        }
        Ok(())
    }
}

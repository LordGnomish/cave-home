// SPDX-License-Identifier: Apache-2.0
//! `shelly:`: the devices by Shelly in the home, a list of their addresses. One with
//! a password is a block with `host` and `password`.
//!
//! Home Assistant 2026.12.3 asks for them in a dialogue, and `host`, `port`,
//! `username` and `password` are its names; `mac` is of this home. Its file has only
//! `coap_port` (`COAP_SCHEMA`, `components/shelly/__init__.py`), the port at which
//! devices of the first generation tell of changes. It counts here as well.
//!
//! Sensors with a battery find the home by themselves, at a port of their own
//! (ADR-042). It is open as soon as the section is there, also with nothing in it:
//! some homes have nothing else by Shelly.

use super::hue::word_of;
use super::somfy::{first_word, port_in};
use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use crate::network::{Addresses, Place};
use cave_home_configuration::{Block, Findings, Value};
use cave_home_finder::{Kind, Known};
use cave_home_shelly::{
    Address, Changes, DeviceStatus, Language, Password, ShellyConfig, ShellyDevice,
};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use tokio::net::lookup_host;

pub struct Shelly;

/// What one of them is, in a message.
const ONE: &str = "a Shelly device";

const AN_ADDRESS: &str = "the address of a Shelly device, such as `192.0.2.30`";

/// The file with the last words of the devices that sleep.
const FILE_NAME: &str = "shelly.json";

/// What stands in the section.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Settings {
    devices: Vec<ShellyDevice>,
    /// Where devices of the first generation tell of changes, if it is not the
    /// usual port.
    coap_port: Option<u16>,
    language: Language,
}

impl Adapter for Shelly {
    const NAME: &'static str = "your Shelly devices";
    type Settings = Settings;
    type Running = cave_home_shelly::Shelly;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Settings> {
        let settings = reading.section("shelly", |section| Some(settings(section)))?;
        let language = match word_of(home).as_str() {
            "de" => Language::German,
            "tr" => Language::Turkish,
            _ => Language::English,
        };
        Some(Settings {
            language,
            ..settings
        })
    }

    async fn start(settings: &Settings, with: &With) -> Result<Self::Running, NotNow> {
        log_line(&match settings.devices.len() {
            0 => "no address of a Shelly device stands in configuration.yaml, so your home waits \
                  for sensors with a battery alone"
                .to_owned(),
            1 => "your home connects to your Shelly device".to_owned(),
            count => format!("your home connects to your {count} Shelly devices"),
        });
        let mut config = ShellyConfig::at_home(settings.devices.clone());
        config.language = settings.language;
        config.memory = Some(with.folder.join(FILE_NAME));
        if let Some(own) = own_address(&with.for_devices).await {
            let networks = Addresses::of_this_computer().all();
            config.changes = changes(own, settings.coap_port, networks);
            if let Some(door) = &mut config.visitors {
                door.set_ip(own);
            }
        }
        let started = Self::Running::start(config, &with.home);
        let running = started.map_err(|error| NotNow::Never(error.to_string()))?;
        if let Some(door) = running.visitors_at() {
            log_line(&format!(
                "Shelly sensors with a battery find your home at ws://{}/",
                Place::of(door)
            ));
        }
        // Then the rules find them in the home. One without power is told by the
        // crate, and comes when it has some.
        first_word(|| running.devices().iter().all(has_spoken)).await;
        Ok(running)
    }

    /// The ones in the settings, also while one of them is away. Those that have
    /// come by themselves are in the home core.
    fn known(settings: &Settings, _: &Path) -> Vec<Known> {
        let devices = settings.devices.iter();
        let known = devices.flat_map(|device| {
            // One behind a name is known as soon as it has answered.
            let addresses: Vec<IpAddr> = device.address.host().parse().into_iter().collect();
            let known = |id: Option<String>| Known {
                kind: Some(Kind::Shelly),
                id,
                addresses: addresses.clone(),
                path: None,
            };
            // Some of the first generation say only half of their MAC address, so
            // the address counts as well.
            let by_address = (!addresses.is_empty()).then(|| known(None));
            let by_mac = device.mac.clone().map(|mac| known(Some(mac)));
            by_mac.into_iter().chain(by_address)
        });
        known.collect()
    }

    async fn stop(running: Self::Running) {
        running.stop().await;
    }
}

/// Whether there is something to say about a device: it is in the home, or it is
/// known why not.
const fn has_spoken(device: &DeviceStatus) -> bool {
    device.mac.is_some() || device.trouble.is_some()
}

/// The address that `written` is, which can be the name of this computer.
async fn own_address(written: &str) -> Option<IpAddr> {
    let mut found = lookup_host((written, 0)).await.ok()?;
    found.next().map(|found| found.ip())
}

/// Where the home hears of changes from devices of the first generation, for a home
/// that is at `own`. They speak IPv4 alone. What they say to everybody is heard in
/// all `networks` of the home, unless somebody has chosen one of its addresses.
fn changes(own: IpAddr, port: Option<u16>, networks: Vec<Ipv4Addr>) -> Option<Changes> {
    let usual = Changes::default();
    let own = match own {
        IpAddr::V6(own) if own.is_unspecified() => Ipv4Addr::UNSPECIFIED,
        IpAddr::V6(own) => own.to_ipv4_mapped()?,
        IpAddr::V4(own) => own,
    };
    Some(Changes {
        listen: SocketAddr::from((own, port.unwrap_or_else(|| usual.listen.port()))),
        networks: if own.is_unspecified() {
            networks
        } else {
            vec![own]
        },
    })
}

/// What stands in the section. What is wrong is told, and then it does not count.
fn settings(section: &Section<'_>) -> Settings {
    let found = section.found;
    let mut settings = Settings::default();
    let mut places = HashSet::new();
    for node in section.items() {
        let device = match &node.value {
            Value::Fields(_) => {
                let Some(block) = node.block(ONE, found) else {
                    continue;
                };
                if node.field("host").is_none() && node.field("coap_port").is_some() {
                    // That is all Home Assistant has in this section.
                    let port = block.take("coap_port", |node| node.to_whole(1..=65_535));
                    settings.coap_port = port.and_then(|port| u16::try_from(port).ok());
                    block.finish();
                    continue;
                }
                device(block, found)
            }
            _ => found
                .value("shelly", node, |node| node.to_parsed(AN_ADDRESS))
                .map(|address: Address| address.into()),
        };
        let Some(device) = device else {
            continue;
        };
        if !places.insert(device.address.clone()) {
            let what = "this Shelly device stands there twice; remove one of the two";
            found.problem(&node.place, what);
        }
        settings.devices.push(device);
    }
    settings
}

/// The device in `block`. If something about it is wrong, that is told.
fn device(block: Block<'_>, found: &Findings) -> Option<ShellyDevice> {
    let host = block.needed("host", |node| node.to_parsed::<Address>(AN_ADDRESS));
    let port = port_in(&block);
    let user = word(&block, "username", "the name of its sign-in", found);
    let secret = word(&block, "password", "the password of the device", found);
    if let (Some(field), None) = (block.field("username"), block.field("password")) {
        let what = "`username` needs the password next to it, behind `password`";
        found.problem(&field.place, what);
    }
    let mac = block.field("mac").and_then(|field| {
        let mac = field.value.to_text().ok().and_then(mac_in);
        if mac.is_none() {
            // Without what stands there, which may be a password.
            let what = "`mac` needs a MAC address such as `00:00:5E:00:53:21`";
            found.problem(&field.place, what);
        }
        mac
    });
    let address = match (host, port) {
        (Some(host), Some(port)) => {
            // It cannot be read with a second one behind it.
            let whole = format!("{host}:{port}").parse().ok();
            if let (None, Some(field)) = (&whole, block.field("port")) {
                let what = "the port stands there twice: `host` has one already";
                found.problem(&field.place, what);
            }
            whole
        }
        (host, _) => host,
    };
    block.finish();
    let password = secret.map(|secret| {
        let mut password = Password::new(secret);
        password.user = user.unwrap_or(password.user);
        password
    });
    Some(ShellyDevice {
        password,
        mac,
        ..ShellyDevice::from(address?)
    })
}

/// The text in the field `name`, as it is: a password can begin with a space. If
/// there is none, that is told, and that it needs `what`.
fn word(
    block: &Block<'_>,
    name: &'static str,
    what: &'static str,
    found: &Findings,
) -> Option<String> {
    let field = block.field(name)?;
    let text = field.value.to_text().ok();
    let text = text.filter(|text| !text.trim().is_empty());
    if text.is_none() {
        found.problem(&field.place, format!("`{name}` needs {what}"));
    }
    text.map(str::to_owned)
}

/// The twelve digits and letters of the MAC address `text`, however they are
/// divided.
fn mac_in(text: &str) -> Option<String> {
    let mac: String = text
        .trim()
        .chars()
        .filter(|c| ![':', '-', '.'].contains(c))
        .collect();
    let is_one = mac.len() == 12 && mac.chars().all(|c| c.is_ascii_hexdigit());
    is_one.then(|| mac.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_finder::{Found, Notice, Standing, Step};
    use std::collections::BTreeMap;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<Settings>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Shelly::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    fn at(address: &str) -> Result<ShellyDevice, Box<dyn std::error::Error>> {
        Ok(ShellyDevice::from(address.parse::<Address>()?))
    }

    #[test]
    fn a_device_is_its_address() -> TestResult {
        for (text, expected) in [
            ("shelly: 192.0.2.30\n", vec!["192.0.2.30"]),
            (
                "shelly:\n  - 192.0.2.30\n  - http://192.0.2.31/\n  - Attic.example.net:8080\n",
                vec!["192.0.2.30", "192.0.2.31", "attic.example.net:8080"],
            ),
            (
                "shelly hall: 192.0.2.30\nshelly attic: [192.0.2.31]\n",
                vec!["192.0.2.30", "192.0.2.31"],
            ),
            // Both have nothing but sensors with a battery.
            ("shelly:\n", vec![]),
            ("shelly: []\n", vec![]),
        ] {
            let (settings, told) = read(text)?;
            let devices = expected.into_iter().map(at).collect::<Result<_, _>>()?;
            let expected = Settings {
                devices,
                ..Settings::default()
            };
            assert_eq!(settings, Some(expected), "{text}");
            assert_eq!(told, [""; 0], "{text}");
        }
        // Without the section no port is open.
        assert_eq!(read("wled: 192.0.2.30\n")?.0, None);
        Ok(())
    }

    #[test]
    fn one_with_a_password_is_a_block() -> TestResult {
        let (settings, told) = read(
            "shelly:\n  - 192.0.2.30\n  - host: 192.0.2.31\n    password: 7788\n    mac: \
             00:00:5e:00:53:21\n  - {host: 192.0.2.32, username: ada, password: ' a b', port: \
             8081, mac: 00005E-005322}\n",
        )?;
        assert_eq!(told, [""; 0]);
        let with_a_name = Password {
            user: "ada".to_owned(),
            secret: " a b".to_owned(),
        };
        let devices = vec![
            at("192.0.2.30")?,
            ShellyDevice {
                password: Some(Password::new("7788")),
                mac: Some("00005E005321".to_owned()),
                ..at("192.0.2.31")?
            },
            ShellyDevice {
                password: Some(with_a_name),
                mac: Some("00005E005322".to_owned()),
                ..at("192.0.2.32:8081")?
            },
        ];
        let devices_read = settings.map(|settings| settings.devices);
        assert_eq!(devices_read, Some(devices));
        Ok(())
    }

    /// The section as it stands in a file for Home Assistant, and next to devices.
    #[test]
    fn the_port_for_the_first_generation_is_that_of_home_assistant() -> TestResult {
        for (text, devices) in [
            ("shelly:\n  coap_port: 5684\n", vec![]),
            (
                "shelly:\n  - 192.0.2.30\n  - coap_port: 5684\n",
                vec![at("192.0.2.30")?],
            ),
        ] {
            let (settings, told) = read(text)?;
            let expected = Settings {
                devices,
                coap_port: Some(5684),
                ..Settings::default()
            };
            assert_eq!((settings, told), (Some(expected), Vec::new()), "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_a_sentence_with_its_line() -> TestResult {
        let needs = "needs the address of a Shelly device, such as `192.0.2.30`";
        for (section, expected) in [
            (
                "- 192.0.2.31/json",
                format!("line 2: `shelly` {needs}, not `192.0.2.31/json`"),
            ),
            (
                "- 192.0.2.310",
                format!("line 2: `shelly` {needs}, not `192.0.2.310`"),
            ),
            (
                "-",
                format!("line 2: there is nothing behind `shelly`; it {needs}"),
            ),
            (
                "- password: a",
                "line 2: a Shelly device needs `host`".to_owned(),
            ),
            (
                "- host:",
                format!("line 2: there is nothing behind `host`; it {needs}"),
            ),
            (
                "- host: a\n    username: ada",
                "line 3: `username` needs the password next to it, behind `password`".to_owned(),
            ),
            (
                "- host: a\n    mac: garage",
                "line 3: `mac` needs a MAC address such as `00:00:5E:00:53:21`".to_owned(),
            ),
            (
                "- host: a:8080\n    port: 8081",
                "line 3: the port stands there twice: `host` has one already".to_owned(),
            ),
            (
                "- host: a\n    port: 0",
                "line 3: `port` needs a whole number from 1 to 65535, not `0`".to_owned(),
            ),
            (
                "- host: a\n    adress: b",
                "line 3: `adress` is not a field of a Shelly device".to_owned(),
            ),
            // It is for all of them.
            (
                "- host: a\n    coap_port: 5684",
                "line 3: `coap_port` is not a field of a Shelly device".to_owned(),
            ),
            (
                "- coap_port: many",
                "line 2: `coap_port` needs a whole number from 1 to 65535, not `many`".to_owned(),
            ),
            (
                "- garage\n  - b\n  - host: Garage",
                "line 4: this Shelly device stands there twice; remove one of the two".to_owned(),
            ),
        ] {
            let (settings, told) = read(&format!("shelly:\n  {section}\n"))?;
            assert_eq!(settings, None, "{section}");
            assert_eq!(told, [expected], "{section}");
        }
        Ok(())
    }

    /// Whoever reads the log is not to see it, also where it stands in the wrong
    /// place.
    #[test]
    fn a_password_is_in_no_message() -> TestResult {
        for section in [
            "- host: a\n    password: [chairs]",
            "- host: a\n    password: {chairs: chairs}",
            "- host: a\n    password: ''",
            "- host: a\n    mac: chairs",
            "- host: http://ada:chairs@192.0.2.30",
            "- http://ada:chairs@192.0.2.30",
            "- host: a\n    'password=chairs': b",
        ] {
            let (settings, told) = read(&format!("shelly:\n  {section}\n"))?;
            assert_eq!(settings, None, "{section}");
            assert_eq!(told.len(), 1, "{section}: {told:?}");
            assert!(!told[0].contains("chairs"), "{section}: {told:?}");
        }
        let (settings, _) = read("shelly: {host: a, username: ada, password: chairs}\n")?;
        let printed = format!("{settings:?}");
        assert!(printed.contains("ada"), "{printed}");
        assert!(!printed.contains("chairs"), "{printed}");
        Ok(())
    }

    /// The home gives somebody this line when it has found a device.
    #[test]
    fn what_was_found_can_be_written_down_as_it_is_said() -> TestResult {
        for (port, expected) in [(80, "192.0.2.30"), (8080, "192.0.2.30:8080")] {
            let found = Found {
                id: "shelly:02005eaa0001".to_owned(),
                kind: Kind::Shelly,
                name: Some("shellyplus1-02005eaa0001".to_owned()),
                model: None,
                unique_id: "02005eaa0001".to_owned(),
                place: cave_home_finder::Place::Network(vec![([192, 0, 2, 30], port).into()]),
                details: BTreeMap::new(),
                also: Vec::new(),
                standing: Standing::New,
                is_here: true,
            };
            let step = Notice::of(&found, cave_home_finder::Language::English, "").step;
            let Step::Line(line) = step else {
                return Err(format!("{step:?}").into());
            };
            let (settings, told) = read(&line)?;
            let devices = settings.map(|settings| settings.devices);
            assert_eq!((devices, told), (Some(vec![at(expected)?]), Vec::new()));
        }
        Ok(())
    }

    #[test]
    fn the_devices_in_the_settings_are_nothing_new() -> TestResult {
        let text = "shelly: [192.0.2.30, attic.example.net, {host: b, mac: 00005e005321}, {host: \
                    192.0.2.31, mac: 00005e005322}]\n";
        let settings = read(text)?.0.ok_or("no devices")?;
        let known = Shelly::known(&settings, Path::new("/"));
        let kind = Some(Kind::Shelly);
        let one = |id: Option<&str>, addresses: &[[u8; 4]]| Known {
            kind,
            id: id.map(str::to_owned),
            addresses: addresses.iter().map(|one| IpAddr::from(*one)).collect(),
            path: None,
        };
        let expected = [
            one(None, &[[192, 0, 2, 30]]),
            one(Some("00005E005321"), &[]),
            one(Some("00005E005322"), &[[192, 0, 2, 31]]),
            one(None, &[[192, 0, 2, 31]]),
        ];
        assert_eq!(known, expected);
        Ok(())
    }

    #[test]
    fn the_names_are_in_the_language_of_the_home() -> TestResult {
        for (language, expected) in [
            (None, Language::English),
            (Some("de-AT"), Language::German),
            (Some("TR"), Language::Turkish),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let read = Shelly::read(&mut home_with("shelly: 192.0.2.30\n")?, &home);
            assert_eq!(read.map(|read| read.language), Some(expected));
        }
        Ok(())
    }

    /// What is for everybody is heard in each network of the home, and what is for
    /// the home alone at the address that somebody has chosen for its devices.
    #[test]
    fn the_first_generation_is_heard_where_the_devices_are() -> TestResult {
        let networks: Vec<Ipv4Addr> = vec!["192.0.2.7".parse()?, "198.51.100.7".parse()?];
        for (own, port, expected) in [
            ("0.0.0.0", None, Some(("0.0.0.0:5683", networks.clone()))),
            ("::", Some(5684), Some(("0.0.0.0:5684", networks.clone()))),
            (
                "192.0.2.7",
                None,
                Some(("192.0.2.7:5683", vec!["192.0.2.7".parse()?])),
            ),
            // They have no such addresses.
            ("2001:db8::7", None, None),
        ] {
            let found = changes(own.parse()?, port, networks.clone());
            let expected = expected.map(|(listen, networks)| {
                let listen = listen.parse();
                listen.map(|listen| Changes { listen, networks })
            });
            assert_eq!(found, expected.transpose()?, "{own}");
        }
        Ok(())
    }
}

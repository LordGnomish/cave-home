// SPDX-License-Identifier: Apache-2.0
//! `esphome:`: the devices with `ESPHome` in the home, a list.
//!
//! `replaces` is the home's own: Home Assistant asks whether a new device stands in
//! for another one.
//!
//! Home Assistant 2026.12.3 asks for them in a dialogue, and `host`, `port` and
//! `password` are its names. The key stands behind `encryption` and `key`, as in
//! the settings of the device itself, from where somebody copies it.
//!
//! What stands behind `key` and `password` is in no message, also if it is wrong
//! and also if it is no secret: whoever reads the log is not to see it.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Expected, Field, Node, Value};
use cave_home_esphome::adapter::{DeviceConfig, Key, MacAddress, Password};
use cave_home_finder::{Kind, Known};
use std::collections::BTreeSet;
use std::future::{Future, ready};
use std::net::Ipv6Addr;
use std::path::Path;

pub struct Esphome;

/// What one of them is, in a message.
const ONE: &str = "an ESPHome device";

/// What to do about a key that is none.
const NO_KEY: &str = "is not the key of an ESPHome device, which has 44 characters and ends with \
                      `=`; copy it from the settings of the device";

const AN_ADDRESS: &str = "needs the address of the device and nothing else, such as `192.0.2.30` \
                          (another port than the usual one stands behind `port`)";

const NO_MAC: &str = "needs a MAC address such as `00:00:5E:00:53:21`";

const WHO_REPLACES: &str =
    "`replaces` needs the MAC address of the new device next to it, behind `mac`";

/// What `check-config` says to somebody who wants the locks.
const LOCKS_ARE_NEW: &str = "locks with ESPHome have not been tried with a real one yet; try \
                             yours at an open door before you rely on it";

const WHERE_THE_KEY_STANDS: &str = "`encryption` needs the key of the device below it: `encryption: {key: !secret key_of_the_lamp}`";

impl Adapter for Esphome {
    const NAME: &'static str = "your ESPHome devices";
    type Settings = Vec<DeviceConfig>;
    type Running = cave_home_esphome::adapter::Esphome;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Vec<DeviceConfig>> {
        reading.section("esphome", settings)
    }

    fn start(
        settings: &Vec<DeviceConfig>,
        with: &With,
    ) -> impl Future<Output = Result<Self::Running, NotNow>> + Send {
        log_line(&match settings.len() {
            1 => "your home connects to your ESPHome device".to_owned(),
            count => format!("your home connects to your {count} ESPHome devices"),
        });
        let started = Self::Running::start_in(&with.folder, settings.clone(), with.home.clone());
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    /// The ones in the settings, also while one of them is away or has another
    /// key.
    fn known(settings: &Vec<DeviceConfig>, _: &Path) -> Vec<Known> {
        let known = settings.iter().map(|device| Known {
            kind: Some(Kind::EspHome),
            id: device.mac.map(|mac| mac.to_string()),
            addresses: device.host.parse().into_iter().collect(),
            path: None,
        });
        // One behind a name is known as soon as it has answered.
        let says_who = |known: &Known| known.id.is_some() || !known.addresses.is_empty();
        known.filter(says_who).collect()
    }

    async fn stop(running: Self::Running) {
        running.stop().await;
    }
}

fn settings(section: &Section<'_>) -> Option<Vec<DeviceConfig>> {
    let mut places = BTreeSet::new();
    let mut devices = Vec::new();
    for node in section.items() {
        let Some(device) = device(node, section) else {
            continue;
        };
        if !places.insert((device.host.to_lowercase(), device.port)) {
            let what = "this ESPHome device stands there twice; remove one of the two";
            section.found.problem(&node.place, what);
        }
        devices.push(device);
    }
    // Without one there is nothing to start.
    (!devices.is_empty()).then_some(devices)
}

/// The device that `node` describes. If something about it is wrong, that is
/// told.
fn device(node: &Node, section: &Section<'_>) -> Option<DeviceConfig> {
    let block = node.block(ONE, section.found)?;
    // Without what stands there: a password can be in an address, and a key be
    // pasted into the line of the MAC address.
    let host = block.field("host").and_then(|field| {
        secret(field, section, AN_ADDRESS, |host| {
            is_an_address(host).then(|| host.to_owned())
        })
    });
    if block.field("host").is_none() {
        let _: Option<()> = block.needed("host", |_| Err(Expected::Text));
    }
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    let key = block.field("encryption").and_then(|field| {
        let Value::Fields(_) = field.value.value else {
            section.found.problem(&field.place, WHERE_THE_KEY_STANDS);
            return None;
        };
        let encryption = field.value.block("`encryption`", section.found)?;
        let Some(key) = encryption.field("key") else {
            section.found.problem(&field.place, WHERE_THE_KEY_STANDS);
            return None;
        };
        encryption.finish();
        secret(key, section, NO_KEY, |text| text.parse::<Key>().ok())
    });
    let password = block.field("password").and_then(|field| {
        let what = "needs the password of the device";
        secret(field, section, what, |text| {
            Some(Password::from(text.to_owned()))
        })
    });
    let name = block.take("name", |node| node.to_text().map(str::to_owned));
    let address_of_a_device = |field| secret(field, section, NO_MAC, |text| text.parse().ok());
    let mac: Option<MacAddress> = block.field("mac").and_then(address_of_a_device);
    let replaces = block.field("replaces");
    if let Some(field) = replaces.filter(|_| block.field("mac").is_none()) {
        section.found.problem(&field.place, WHO_REPLACES);
    }
    let replaces = replaces.and_then(address_of_a_device);
    let locks = block.take("locks", Node::to_bool);
    if let Some(field) = block.field("locks").filter(|_| locks == Some(true)) {
        section.found.note(&field.place, LOCKS_ARE_NEW);
    }
    block.finish();
    let mut device = DeviceConfig::new(host?);
    if let Some(port) = port.and_then(|port| u16::try_from(port).ok()) {
        device.port = port;
    }
    Some(DeviceConfig {
        key,
        password,
        name,
        mac,
        replaces,
        locks,
        ..device
    })
}

/// Whether `host` is an address or a name in the network, and nothing besides.
fn is_an_address(host: &str) -> bool {
    let is_no_name = |c: char| c.is_whitespace() || c.is_control() || ":/@[]".contains(c);
    // `fe80::1%eth0` says through which network the address is reached.
    let (address, network) = host.split_once('%').unwrap_or((host, "eth0"));
    let is_ipv6 = address.parse::<Ipv6Addr>().is_ok();
    let is_one = is_ipv6 && !network.is_empty() && !network.contains(is_no_name);
    is_one || (!host.is_empty() && !host.contains(is_no_name))
}

/// What `read` makes of the text in `field`. If it makes nothing of it, `wrong`
/// says so without the text.
fn secret<T>(
    field: &Field,
    section: &Section<'_>,
    wrong: &str,
    read: impl FnOnce(&str) -> Option<T>,
) -> Option<T> {
    let text = field.value.to_text().ok().map(str::trim);
    let found = text.filter(|text| !text.is_empty()).and_then(read);
    if found.is_none() {
        let what = format!("`{}` {wrong}", field.name);
        section.found.problem(&field.place, what);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// 32 times the letter A.
    const KEY: &str = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE=";

    fn read(section: &str) -> std::io::Result<(Option<Vec<DeviceConfig>>, Vec<String>)> {
        let mut reading = home_with(&format!("esphome:{section}\n"))?;
        let settings = Esphome::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn the_devices_in_the_settings_are_nothing_new() -> TestResult {
        let section = " [{host: 192.0.2.30}, {host: a.example.net, mac: 00005e005321}, {host: b}]";
        let settings = read(section)?.0.ok_or("no device")?;
        let known = Esphome::known(&settings, Path::new("/"));
        let kind = Some(Kind::EspHome);
        let expected = [
            Known {
                kind,
                addresses: vec!["192.0.2.30".parse()?],
                ..Known::default()
            },
            Known {
                kind,
                id: Some("00:00:5E:00:53:21".to_owned()),
                ..Known::default()
            },
        ];
        assert_eq!(known, expected);
        Ok(())
    }

    #[test]
    fn a_device_is_its_address_and_what_there_is_to_know_about_it() -> TestResult {
        let garage = DeviceConfig::new("192.0.2.30");
        let attic = DeviceConfig {
            port: 6054,
            key: Some(Key::from([b'A'; 32])),
            password: Some(Password::from("7".to_owned())),
            name: Some("attic".to_owned()),
            mac: Some("00:00:5E:00:53:21".parse()?),
            replaces: Some("00:00:5E:00:53:20".parse()?),
            ..DeviceConfig::new("attic.example.net")
        };
        let of_the_attic = format!(
            "{{host: ' attic.example.net', port: 6054, encryption: {{key: {KEY}}}, password: 7, \
             name: attic, mac: 00005e005321, replaces: '00:00:5E:00:53:20'}}"
        );
        for (section, expected) in [
            (String::new(), None),
            (" []".to_owned(), None),
            // One of them needs no list.
            (
                "\n  host: 192.0.2.30".to_owned(),
                Some(vec![garage.clone()]),
            ),
            (
                format!("\n  - host: 192.0.2.30\n  - {of_the_attic}"),
                Some(vec![garage, attic]),
            ),
        ] {
            let (settings, told) = read(&section)?;
            assert_eq!(settings, expected, "{section}");
            assert_eq!(told, [""; 0], "{section}");
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_a_sentence_with_its_line() -> TestResult {
        for (section, expected) in [
            ("\n  - port: 6053", "line 2: an ESPHome device needs `host`"),
            (
                "\n  - host: ''",
                "line 2: `host` needs the address of the device and nothing else, such as \
                 `192.0.2.30` (another port than the usual one stands behind `port`)",
            ),
            (
                "\n  - host: a\n    port: 70000",
                "line 3: `port` needs a whole number from 1 to 65535, not `70000`",
            ),
            (
                "\n  - host: a\n    mac: garage",
                "line 3: `mac` needs a MAC address such as `00:00:5E:00:53:21`",
            ),
            (
                "\n  - host: http://home:chairs@192.0.2.30",
                "line 2: `host` needs the address of the device and nothing else, such as \
                 `192.0.2.30` (another port than the usual one stands behind `port`)",
            ),
            (
                "\n  - host: a\n    replaces: 00:00:5E:00:53:21",
                "line 3: `replaces` needs the MAC address of the new device next to it, behind \
                 `mac`",
            ),
            (
                "\n  - host: a\n    adress: b",
                "line 3: `adress` is not a field of an ESPHome device",
            ),
            (
                "\n  - host: garage\n  - host: b\n  - host: Garage",
                "line 4: this ESPHome device stands there twice; remove one of the two",
            ),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings, None, "{section}");
            assert_eq!(told, [expected], "{section}");
        }
        Ok(())
    }

    #[test]
    fn an_address_is_only_an_address() {
        for host in [
            "192.0.2.30",
            "garage.local",
            "garage",
            "2001:db8::30",
            "2001:DB8::30",
            "fe80::1%eth0",
        ] {
            assert!(is_an_address(host), "{host}");
        }
        for host in [
            "",
            "192.0.2.30:6053",
            "garage:6053",
            "esp://garage",
            "http://192.0.2.30/",
            "[2001:db8::30]:6053",
            "192.0.2.30/24",
            "my garage",
            "me@garage",
            "fe80::1%",
            "fe80::1%eth0:6053",
        ] {
            assert!(!is_an_address(host), "{host}");
        }
    }

    /// They have not been tried with a real one, and somebody who wants them reads
    /// that.
    #[test]
    fn locks_are_there_when_somebody_asks_for_them() -> TestResult {
        let note = format!("line 2: {LOCKS_ARE_NEW}");
        for (more, expected, said) in [
            ("", None, None),
            (", locks: false", Some(false), None),
            (", locks: true", Some(true), Some(note)),
        ] {
            let (settings, told) = read(&format!("\n  - {{host: a{more}}}"))?;
            let settings = settings.ok_or("no device")?;
            assert_eq!(settings.first().map(|device| device.locks), Some(expected));
            assert_eq!(told, Vec::from_iter(said), "{more}");
        }
        let (settings, told) = read("\n  - {host: a, locks: front}")?;
        assert_eq!(settings, None);
        assert_eq!(told.len(), 1, "{told:?}");
        Ok(())
    }

    /// Somebody has copied half of it, or written it in the wrong place. It is
    /// still the key of a door.
    #[test]
    fn a_key_or_a_password_that_is_wrong_is_not_in_the_message() -> TestResult {
        let no_key = format!("line 3: `key` {NO_KEY}");
        let no_place = format!("line 3: {WHERE_THE_KEY_STANDS}");
        for (field, expected) in [
            ("encryption: {key: QUFBQUFB}", &*no_key),
            ("encryption: {key: [QUFBQUFB]}", &*no_key),
            ("encryption: {key: null}", &*no_key),
            ("encryption: QUFBQUFB", &*no_place),
            ("encryption: 'key:QUFBQUFB'", &*no_place),
            ("encryption: [QUFBQUFB]", &*no_place),
            ("encryption: {}", &*no_place),
            ("encryption:", &*no_place),
            (
                "password: [QUFBQUFB]",
                "line 3: `password` needs the password of the device",
            ),
            (
                "password: ''",
                "line 3: `password` needs the password of the device",
            ),
        ] {
            let (settings, told) = read(&format!("\n  - host: a\n    {field}"))?;
            assert_eq!(settings, None, "{field}");
            assert_eq!(told, [expected], "{field}");
        }
        let (settings, _) = read(&format!("\n  - {{host: a, encryption: {{key: {KEY}}}}}"))?;
        let printed = format!("{settings:?}");
        assert!(
            printed.contains("host") && !printed.contains(KEY),
            "{printed}"
        );
        Ok(())
    }
}

// SPDX-License-Identifier: Apache-2.0
//! `shelly:`: the devices by Shelly in the home, a list of their addresses. One with
//! a password is a block with `host` and `password`.
//!
//! Home Assistant 2026.12.3 asks for them in a dialogue, and `host`, `port`,
//! `username` and `password` are its names; `mac` is of this home. Its file has only
//! `coap_port` (`COAP_SCHEMA`, `components/shelly/__init__.py`), the port at which
//! devices of the first generation tell of changes. It counts here as well.
//!
//! Sensors with a battery find the home by themselves, at a port of their own. It is
//! open as soon as the section is there, also with nothing in it: some homes have
//! nothing else by Shelly.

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

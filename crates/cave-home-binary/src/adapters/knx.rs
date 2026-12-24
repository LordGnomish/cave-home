// SPDX-License-Identifier: Apache-2.0
//! `knx:`: a KNX installation. What is in the house stands there as in Home
//! Assistant (<https://www.home-assistant.io/integrations/knx/>), and is
//! read by [`cave_home_knx::installation`].
//!
//! How the home reaches the bus stands there as well, in the fields that Home
//! Assistant had for it before it asked in a dialogue: `tunneling` with a `host`,
//! `tunneling_tcp`, or `routing`.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Node};
use cave_home_finder::{Kind, Known};
use cave_home_knx::IndividualAddress;
use cave_home_knx::home::KnxConfig;
use cave_home_knx::installation;
use cave_home_knx::knxip::KNXIP_PORT;
use cave_home_knx::line::Way;
use std::future::{Future, ready};
use std::path::Path;

pub struct Knx;

/// The ways to the bus, of which there is one.
const WAYS: [&str; 3] = ["tunneling", "tunneling_tcp", "routing"];

/// What else is about the way, and about how often something is asked.
const ABOUT_THE_WAY: [&str; 3] = ["individual_address", "multicast_group", "multicast_port"];
const UNUSED: [&str; 2] = ["rate_limit", "state_updater"];

impl Adapter for Knx {
    const NAME: &'static str = "your KNX installation";
    type Settings = KnxConfig;
    type Running = cave_home_knx::home::Knx;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<KnxConfig> {
        reading.section("knx", settings)
    }

    fn start(
        settings: &KnxConfig,
        with: &With,
    ) -> impl Future<Output = Result<Self::Running, NotNow>> + Send {
        let line = format!("your home connects to {}", settings.line.way);
        log_line(&with.hiding.without_secrets(&line));
        let started = Self::Running::start(settings.clone(), &with.home);
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    /// A home has one way to the bus, so every interface is known.
    fn known(_: &KnxConfig, _: &Path) -> Vec<Known> {
        vec![Known {
            kind: Some(Kind::KnxGateway),
            ..Known::default()
        }]
    }

    async fn stop(running: Self::Running) {
        running.stop().await;
    }
}

fn settings(section: &Section<'_>) -> Option<KnxConfig> {
    let node = section.one()?;
    let way = way(node, section);
    // What is left is for the other reader.
    let ours = [&WAYS[..], &ABOUT_THE_WAY, &UNUSED].concat();
    let text = section.text_of(&node.without(&ours));
    let installation = match installation::from_text(text.as_str()) {
        Ok(installation) => installation,
        Err(problems) => {
            for problem in problems {
                let what = with_its_thing(problem.thing, &problem.kind);
                section
                    .found
                    .problem(text.place(problem.line), text.hide(&what));
            }
            return None;
        }
    };
    // The adapter writes them into the log without a file.
    let mut installation = installation;
    installation.is_from(|line| text.place(line).to_string());
    for note in installation.notes.drain(..) {
        let what = with_its_thing(note.thing, &note.kind);
        section.found.note(text.place(note.line), text.hide(&what));
    }
    Some(KnxConfig::new(way?, installation))
}

/// The sentence with the thing it is about in front, a lamp say.
fn with_its_thing(thing: Option<installation::ThingName>, what: &impl ToString) -> String {
    let what = what.to_string();
    thing.map_or_else(|| what.clone(), |thing| format!("{thing}: {what}"))
}

/// How the home reaches the bus.
fn way(node: &Node, section: &Section<'_>) -> Option<Way> {
    let block = node.block("your KNX installation", section.found)?;
    let given: Vec<&str> = WAYS
        .into_iter()
        .filter(|name| block.field(name).is_some())
        .collect();
    let &[name] = given.as_slice() else {
        let what = if given.is_empty() {
            "your KNX installation needs the address of your KNX interface, as in `tunneling: \
             {host: 192.0.2.20}`"
        } else {
            "there is one way to your KNX installation: `tunneling`, `tunneling_tcp` or `routing`"
        };
        section.found.problem(block.place(), what);
        return None;
    };
    block.unused(&UNUSED);
    let way = &block.field(name)?.value;
    let way = way.block("the way to your KNX interface", section.found)?;
    let port = |block: &Block<'_>, name| {
        let port = block.take(name, |node| node.to_whole(1..=65_535));
        port.and_then(|port| u16::try_from(port).ok())
            .unwrap_or(KNXIP_PORT)
    };
    let found = if name == "routing" {
        let usual = Way::routing();
        let Way::Routing {
            group,
            port: _,
            local: _,
            address,
        } = usual
        else {
            return None;
        };
        let an_address = "an address such as `192.0.2.7`";
        let address_on_the_bus = block.take("individual_address", |node| {
            let text = node.to_text()?;
            let expected = Expected::Said("an address on the bus, such as `1.1.250`");
            IndividualAddress::parse(text).map_err(|_| expected)
        });
        Some(Way::Routing {
            group: block
                .take("multicast_group", |node| node.to_parsed(an_address))
                .unwrap_or(group),
            port: port(&block, "multicast_port"),
            local: way.take("local_ip", |node| node.to_parsed(an_address)),
            address: address_on_the_bus.unwrap_or(address),
        })
    } else {
        let address = if way.field("host").is_some() {
            house::address(&way, KNXIP_PORT, section.found)
        } else {
            // A port that is wrong is told at once.
            let _ = port(&way, "port");
            way.needed("host", |_| Ok(())).and(None)
        };
        let place = address.map(|address| (address.host().to_owned(), address.port()));
        if name == "tunneling" {
            let route_back = way.take("route_back", Node::to_bool).unwrap_or_default();
            way.unused(&["local_ip"]);
            place.map(|(host, port)| Way::Udp {
                host,
                port,
                route_back,
            })
        } else {
            place.map(|(host, port)| Way::Tcp { host, port })
        }
    };
    way.finish();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use std::net::Ipv4Addr;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(fields: &str) -> std::io::Result<(Option<KnxConfig>, Vec<String>)> {
        let mut reading = home_with(&format!("knx: {{{fields}}}\n"))?;
        let settings = Knx::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn the_way_to_the_bus_stands_in_the_section() -> TestResult {
        let host = "192.0.2.20".to_owned();
        for (fields, expected) in [
            ("tunneling: {host: 192.0.2.20}", Way::tunnel(&*host)),
            (
                "tunneling: {host: 192.0.2.20, port: 3700, route_back: true}",
                Way::Udp {
                    host: host.clone(),
                    port: 3700,
                    route_back: true,
                },
            ),
            (
                "tunneling_tcp: {host: 192.0.2.20}",
                Way::Tcp {
                    host: host.clone(),
                    port: 3671,
                },
            ),
            ("routing: {}", Way::routing()),
            (
                "routing: {local_ip: 192.0.2.7}, individual_address: 1.1.250, multicast_group: \
                 233.252.0.99, multicast_port: 3700",
                Way::Routing {
                    group: Ipv4Addr::new(233, 252, 0, 99),
                    port: 3700,
                    local: Some(Ipv4Addr::new(192, 0, 2, 7)),
                    address: IndividualAddress::parse("1.1.250")?,
                },
            ),
        ] {
            let (settings, told) = read(fields)?;
            assert_eq!(settings.ok_or("no way")?.line.way, expected, "{fields}");
            assert_eq!(told, [""; 0], "{fields}");
        }
        Ok(())
    }

    /// What stands there is not repeated: people copy addresses from a browser.
    #[test]
    fn the_address_of_the_interface_is_an_address() -> TestResult {
        let alone = "line 1: `host` is the address alone, such as `192.0.2.10`, without a name \
                     and a password";
        let none = "line 1: `host` needs the address of a device in your home, such as \
                    `192.0.2.10`";
        for (host, expected) in [
            ("http://me@192.0.2.20/", alone),
            ("192.0.2.20/page", none),
            ("", none),
        ] {
            for way in ["tunneling", "tunneling_tcp"] {
                let (settings, told) = read(&format!("{way}: {{host: \"{host}\"}}"))?;
                assert!(settings.is_none(), "{way} {host}");
                assert_eq!(told, [expected], "{way} {host}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_port_without_a_host_is_read_as_well() -> TestResult {
        for way in ["tunneling", "tunneling_tcp"] {
            let (settings, told) = read(&format!("{way}: {{port: 99999}}"))?;
            assert!(settings.is_none(), "{way}");
            assert_eq!(told.len(), 2, "{way}: {told:?}");
            assert!(told.iter().any(|told| told.contains("`port`")), "{told:?}");
        }
        Ok(())
    }

    #[test]
    fn what_is_in_the_house_is_for_the_other_reader() -> TestResult {
        let (settings, told) = read(
            "tunneling: {host: a, local_ip: b}, rate_limit: 20, light: [{name: Hall, address: \
             1/0/1}], fan: []",
        )?;
        let installation = settings.ok_or("no house")?.installation;
        let things: Vec<String> = installation
            .things()
            .map(|thing| thing.name.to_owned())
            .collect();
        assert_eq!(things, ["Hall"]);
        assert_eq!(installation.notes, []);
        assert_eq!(
            told,
            [
                "line 1: `local_ip` of the way to your KNX interface is not used yet",
                "line 1: `rate_limit` of your KNX installation is not used yet",
                "line 1: `fan` is not possible yet; nothing of it is in the home",
            ]
        );
        Ok(())
    }

    /// What the home says about a thing later on names the place in the file of
    /// the household, and not in what the other reader has got.
    #[test]
    fn a_thing_knows_its_place_in_the_file() -> TestResult {
        let mut reading = home_with(
            "# My home\n\nknx:\n  tunneling: {host: 192.0.2.20}\n\n  light:\n    # Upstairs\n    \
             - name: Hall\n      address: 1/0/1\n",
        )?;
        let settings = Knx::read(&mut reading, &HomeSettings::default());
        let installation = settings.ok_or("no house")?.installation;
        let places: Vec<String> = installation.things().map(|thing| thing.place).collect();
        assert_eq!(places, ["configuration.yaml, line 8"]);
        Ok(())
    }

    /// There is one way to the bus, so nobody has to add another interface.
    #[test]
    fn the_interface_in_the_settings_is_nothing_new() -> TestResult {
        for fields in [
            "tunneling: {host: 192.0.2.30}",
            "tunneling_tcp: {host: interface.example.org}",
            "routing: {}",
        ] {
            let settings = read(fields)?.0.ok_or("no way")?;
            let known = Knx::known(&settings, Path::new("/"));
            let expected = Known {
                kind: Some(Kind::KnxGateway),
                ..Known::default()
            };
            assert_eq!(known, [expected], "{fields}");
        }
        Ok(())
    }
}

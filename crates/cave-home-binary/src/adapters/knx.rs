// SPDX-License-Identifier: Apache-2.0
//! `knx:`: a KNX installation. What is in the house stands there as in Home
//! Assistant 2026.5.2 (<https://www.home-assistant.io/integrations/knx/>), and is
//! read by [`cave_home_knx::installation`].
//!
//! How the home reaches the bus stands there as well, in the fields that Home
//! Assistant had for it before it asked in a dialogue: `tunneling` with a `host`,
//! `tunneling_tcp`, or `routing`.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Node};
use cave_home_knx::IndividualAddress;
use cave_home_knx::home::KnxConfig;
use cave_home_knx::installation;
use cave_home_knx::knxip::KNXIP_PORT;
use cave_home_knx::line::Way;
use std::future::{Future, ready};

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
        let host = way.needed("host", |node| {
            let host = node.to_text()?.trim().to_owned();
            let expected = Expected::Said("the address of your KNX interface");
            (!host.is_empty()).then_some(host).ok_or(expected)
        });
        let port = port(&way, "port");
        if name == "tunneling" {
            let route_back = way.take("route_back", Node::to_bool).unwrap_or_default();
            way.unused(&["local_ip"]);
            host.map(|host| Way::Udp {
                host,
                port,
                route_back,
            })
        } else {
            host.map(|host| Way::Tcp { host, port })
        }
    };
    way.finish();
    found
}

// SPDX-License-Identifier: Apache-2.0
//! What several adapters read in the same way: where a device in the house is,
//! how often it is asked, and what the home as a whole says about itself.

use crate::configuration::{HomeSettings, Section};
use cave_home_configuration::{Block, Findings, Node, Place, Value};
use cave_home_energy::{Address, Lang, Pace};
use cave_home_finder::{Kind, Known};
use cave_home_solar_forecast::Site;
use std::time::Duration;

const NO_HOST: &str = "`host` is missing: the address of the device";

/// The fields of `node`, which is `what`: `an inverter`. Without the space behind
/// a colon there are none, and the whole line is one text. That can have a
/// password in it, so it is told without the text.
pub fn block<'n>(node: &'n Node, what: &'static str, found: &'n Findings) -> Option<Block<'n>> {
    block_like(node, what, "host: 192.0.2.10", found)
}

/// The same for something without an address, with one of its fields as the
/// `example`.
pub fn block_like<'n>(
    node: &'n Node,
    what: &'static str,
    example: &str,
    found: &'n Findings,
) -> Option<Block<'n>> {
    let is_without_space = match &node.value {
        Value::Text { .. } => true,
        Value::Fields(fields) => fields.iter().any(|field| field.name.contains(':')),
        _ => false,
    };
    if is_without_space {
        let what =
            format!("{what} needs fields with a name, a colon and a space, such as `{example}`");
        found.problem(&node.place, what);
        return None;
    }
    node.block(what, found)
}

/// Whether there is nothing in the section `name`, whose content is `node`. That
/// is told: somebody has forgotten the address, or has taken the last device out
/// and left the name of the section.
pub fn has_nothing(node: &Node, name: &str, found: &Findings) -> bool {
    let has_nothing = matches!(node.value, Value::Nothing);
    if has_nothing {
        let what = format!("{NO_HOST}; if there is none any more, take `{name}:` out");
        found.problem(&node.place, what);
    }
    has_nothing
}

/// The devices in the section `name`, each with an address. Without anything below its name
/// the address is missing; an empty list is a home without such a device.
pub fn devices<'r>(section: &Section<'r>, name: &str) -> impl Iterator<Item = &'r Node> + use<'r> {
    for node in &section.nodes {
        has_nothing(node, name, section.found);
    }
    let nodes = section.nodes.clone().into_iter();
    nodes.flat_map(Node::items)
}

/// A device of this kind that the home reaches at `host`, a number or a name, for
/// the finder.
pub fn known(kind: Kind, host: &str) -> Known {
    let bare = host.trim_matches(['[', ']']);
    let mut known = Known {
        kind: Some(kind),
        ..Known::default()
    };
    match bare.parse() {
        Ok(ip) => known.addresses.push(ip),
        // A device says its own name when it introduces itself.
        Err(_) => known.id = Some(bare.to_owned()),
    }
    known
}

/// The addresses that have been read, and where they stand. A device that is
/// asked twice may answer once only.
#[derive(Default)]
pub struct Addresses<'n>(Vec<(Address, Pace, &'n Place)>);

impl<'n> Addresses<'n> {
    /// Whether `address` stands there already. With another pace, or if it `can`
    /// not be there `twice` at all, that is told at `place`, without the address.
    pub fn has(
        &mut self,
        address: &Address,
        asked: Pace,
        place: &'n Place,
        can_be_twice: bool,
        found: &Findings,
    ) -> bool {
        let known = self.0.iter().find(|(known, ..)| known == address);
        let Some((_, before, first)) = known else {
            self.0.push((address.clone(), asked, place));
            return false;
        };
        if !can_be_twice {
            let what = format!("this address stands in {first} already");
            found.problem(place, what);
        } else if *before != asked {
            let what =
                format!("this address stands in {first} already, with another `scan_interval`");
            found.problem(place, what);
        }
        true
    }
}

/// The address in `host` and `port`. Without a port it is `usual`, as it is with
/// one behind the `host`.
///
/// What stands there is not repeated: people copy addresses with a password in
/// them from their browser.
pub fn address(block: &Block<'_>, usual: u16, found: &Findings) -> Option<Address> {
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    let port = port.and_then(|port| u16::try_from(port).ok());
    let Some(field) = block.field("host") else {
        found.problem(block.place(), NO_HOST);
        return None;
    };
    let place = &field.value.place;
    let host = field.value.to_text().unwrap_or_default();
    let Ok(address) = Address::read(host, port.unwrap_or(usual)) else {
        let what = if host.contains('@') {
            "`host` is the address alone, such as `192.0.2.10`, without a name and a password"
        } else {
            "`host` needs the address of a device in your home, such as `192.0.2.10`"
        };
        found.problem(place, what);
        return None;
    };
    if port.is_some_and(|port| port != address.port()) {
        let what = "`host` has another port behind it than the one in `port`";
        found.problem(place, what);
        return None;
    }
    Some(address)
}

/// How long the home waits for the device, and how often it asks: every ten
/// seconds, or as `scan_interval` says.
pub fn pace(block: &Block<'_>) -> Pace {
    let usual = Pace::default();
    let seconds = block.take("scan_interval", |node| node.to_whole(1..=3600));
    let seconds = seconds.and_then(|seconds| u64::try_from(seconds).ok());
    Pace {
        poll: seconds.map_or(usual.poll, Duration::from_secs),
        ..usual
    }
}

/// The language of the names of new sensors.
pub fn language(home: &HomeSettings) -> Lang {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "de" => Lang::De,
        "tr" => Lang::Tr,
        _ => Lang::En,
    }
}

/// Where the sun shines on the home, if somebody has said where it is.
pub fn site(home: &HomeSettings) -> Option<Site> {
    let place = home.place?;
    Site::new(place.latitude(), place.longitude()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_of_the_home_is_that_of_the_names() {
        for (language, expected) in [
            (None, Lang::En),
            (Some("de"), Lang::De),
            (Some("de-AT"), Lang::De),
            (Some("TR"), Lang::Tr),
            (Some("fr"), Lang::En),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            assert_eq!(super::language(&home), expected, "{language:?}");
        }
    }
}

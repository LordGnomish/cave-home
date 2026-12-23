// SPDX-License-Identifier: Apache-2.0
//! Which sightings are of the same device.
//!
//! 1. The ones that share an id.
//! 2. At one address: a Hue bridge is an accessory for Apple Home as well, and
//!    a television plays over `AirPlay`. Such a side belongs to the one device
//!    at that address. Where several are, a computer with several programs for
//!    example, nobody can say to which, and everything stays by itself.

use crate::kind::Kind;
use crate::sighting::Sighting;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

/// Sightings, and for each one the first of its device.
struct Links(Vec<usize>);

impl Links {
    fn first(&mut self, mut at: usize) -> usize {
        let mut first = at;
        while let Some(next) = self.0.get(first).filter(|next| **next != first) {
            first = *next;
        }
        while let Some(next) = self.0.get_mut(at).filter(|next| **next != first) {
            at = std::mem::replace(next, first);
        }
        first
    }

    fn join(&mut self, one: usize, other: usize) {
        let (one, other) = (self.first(one), self.first(other));
        if let Some(place) = self.0.get_mut(one.max(other)) {
            *place = one.min(other);
        }
    }
}

/// What is known of one device at an address, while it is decided who belongs
/// together.
#[derive(Debug, Clone)]
struct Party {
    first: usize,
    kind: Kind,
    has_mac: bool,
    /// The services it has announced there.
    services: BTreeSet<String>,
}

/// The sightings, those of each device together.
pub fn groups(sightings: Vec<Sighting>) -> Vec<Vec<Sighting>> {
    let mut links = Links((0..sightings.len()).collect());
    let mut by_id: HashMap<&str, usize> = HashMap::new();
    for (at, one) in sightings.iter().enumerate() {
        for id in &one.ids {
            let first = *by_id.entry(id).or_insert(at);
            links.join(first, at);
        }
    }
    let mut by_address: BTreeMap<IpAddr, Vec<usize>> = BTreeMap::new();
    for (at, one) in sightings.iter().enumerate() {
        for ip in one.ips() {
            by_address.entry(ip).or_default().push(at);
        }
    }
    for at in by_address.values() {
        join_at_address(&sightings, at, &mut links);
    }
    let mut groups: BTreeMap<usize, Vec<Sighting>> = BTreeMap::new();
    for (at, one) in sightings.into_iter().enumerate() {
        groups.entry(links.first(at)).or_default().push(one);
    }
    groups.into_values().collect()
}

fn join_at_address(sightings: &[Sighting], places: &[usize], links: &mut Links) {
    let mut parties: BTreeMap<usize, Party> = BTreeMap::new();
    for at in places {
        let Some(one) = sightings.get(*at) else {
            continue;
        };
        let first = links.first(*at);
        let party = parties.entry(first).or_insert_with(|| Party {
            first,
            kind: one.kind,
            has_mac: false,
            services: BTreeSet::new(),
        });
        party.kind = party.kind.min(one.kind);
        party.has_mac |= one.ids.iter().any(|id| id.starts_with("mac:"));
        let service =
            |id: &String| Some(id.strip_prefix("service:")?.split_once("._")?.1.to_owned());
        party.services.extend(one.ids.iter().filter_map(service));
    }
    let mut mains: Vec<Party> = Vec::new();
    let mut sides: BTreeMap<Kind, Vec<Party>> = BTreeMap::new();
    for party in parties.into_values() {
        if party.kind.is_a_side() {
            sides.entry(party.kind).or_default().push(party);
        } else if let Some(main) = mains.iter_mut().find(|main| is_the_same(main, &party)) {
            links.join(main.first, party.first);
            main.has_mac |= party.has_mac;
            main.services.extend(party.services);
        } else {
            mains.push(party);
        }
    }
    let single = sides.into_values().filter_map(|mut parties| {
        let party = parties.pop()?;
        parties.is_empty().then_some(party.first)
    });
    let mut one = match mains.as_slice() {
        [] => None,
        [main] => Some(main.first),
        _ => return,
    };
    for side in single {
        links.join(*one.get_or_insert(side), side);
    }
}

/// Whether two devices of the same kind at the same address are one: if they
/// had different hardware addresses, or had announced the same service twice,
/// they would be two. A console has several hardware addresses.
fn is_the_same(one: &Party, other: &Party) -> bool {
    one.kind == other.kind
        && one.services.is_disjoint(&other.services)
        && (!(one.has_mac && other.has_mac) || one.kind == Kind::UnifiConsole)
}

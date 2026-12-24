// SPDX-License-Identifier: Apache-2.0
//! What the home has, in an order in which a device is found at once: a home
//! can have thousands of devices, and there can be as many in its network.

use crate::found::{Found, Known, Place};
use crate::kind::Kind;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

/// Everything the home has. What has an id counts by its id alone: tomorrow its
/// address can be that of another device.
#[derive(Debug, Default)]
pub struct AtHome {
    /// All devices of these kinds are at home.
    kinds: HashSet<Kind>,
    /// By the bare id, in the order in which the home has named them.
    ids: HashMap<String, Vec<Device>>,
    /// Without an id, each with the kind it has to be of.
    addresses: HashSet<(IpAddr, Option<Kind>)>,
    paths: HashSet<(PathBuf, Option<Kind>)>,
}

#[derive(Debug)]
struct Device {
    /// Its place among all that the home has named.
    number: usize,
    kind: Option<Kind>,
    addresses: Vec<IpAddr>,
}

/// An id without the characters that are written between its digits.
pub fn bare(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase()
}

impl AtHome {
    pub fn new(known: Vec<Known>) -> Self {
        let mut all = Self::default();
        for (number, known) in known.into_iter().enumerate() {
            let Known {
                kind,
                id,
                addresses,
                path,
            } = known;
            if let Some(kind) =
                kind.filter(|_| id.is_none() && addresses.is_empty() && path.is_none())
            {
                all.kinds.insert(kind);
                continue;
            }
            let id = id.map(|id| bare(&id)).filter(|id| !id.is_empty());
            if let Some(id) = id {
                let device = Device {
                    number,
                    kind,
                    addresses,
                };
                all.ids.entry(id).or_default().push(device);
                continue;
            }
            all.addresses
                .extend(addresses.into_iter().map(|ip| (ip, kind)));
            all.paths.extend(path.map(|path| (path, kind)));
        }
        all
    }

    fn by_id<'a>(&'a self, ids: &'a BTreeSet<String>) -> impl Iterator<Item = &'a Device> {
        ids.iter().filter_map(|id| self.ids.get(id)).flatten()
    }

    /// Whether `found` is at home; `ids` are its bare ones.
    pub fn has(&self, found: &Found, ids: &BTreeSet<String>) -> bool {
        let kinds = [None, Some(found.kind)];
        self.kinds.contains(&found.kind)
            || self.by_id(ids).any(|device| kinds.contains(&device.kind))
            || kinds.iter().any(|kind| match &found.place {
                Place::Stick(path) => self.paths.contains(&(path.clone(), *kind)),
                Place::Network(addresses) => addresses
                    .iter()
                    .any(|address| self.addresses.contains(&(address.ip(), *kind))),
            })
    }

    /// If the home reaches this device at an address it does not have any more:
    /// that address, and where it is now.
    pub fn moved(
        &self,
        found: &Found,
        ids: &BTreeSet<String>,
    ) -> Option<(Vec<IpAddr>, BTreeSet<IpAddr>)> {
        let Place::Network(now) = &found.place else {
            return None;
        };
        if !found.is_here {
            return None;
        }
        let now: BTreeSet<IpAddr> = now.iter().map(SocketAddr::ip).collect();
        let has_left = |device: &&Device| {
            let is_there = device.addresses.iter().any(|ip| now.contains(ip));
            // Without an address of the same family there is nothing to
            // compare; it may not have said that one yet.
            let is_comparable = device
                .addresses
                .iter()
                .any(|ip| now.iter().any(|other| other.is_ipv4() == ip.is_ipv4()));
            !is_there && is_comparable
        };
        let first = self.by_id(ids).filter(has_left);
        let from = first.min_by_key(|device| device.number)?.addresses.clone();
        Some((from, now))
    }
}

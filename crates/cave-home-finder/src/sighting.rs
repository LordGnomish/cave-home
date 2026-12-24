// SPDX-License-Identifier: Apache-2.0
//! A device, seen in one way.

use crate::kind::Kind;
use crate::text::{clean, hex};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Instant;

/// One way in which a device was seen, with what it says about itself there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    pub kind: Kind,
    pub name: Option<String>,
    pub model: Option<String>,
    /// What the adapter for this kind knows it by.
    pub unique_id: String,
    /// All it can be recognised by, each with what sort of id it is in front:
    /// two sightings that share one are the same device.
    pub ids: BTreeSet<String>,
    /// Where it is in the network, the best address first.
    pub addresses: Vec<SocketAddr>,
    /// Where it is on this computer, for a stick.
    pub path: Option<PathBuf>,
    /// What else an adapter wants to know, see [`crate::Found::details`].
    pub details: BTreeMap<String, String>,
    pub heard: Instant,
    /// How good this way is for knowing the address: the larger, the better.
    pub trust: u8,
}

impl Sighting {
    pub fn new(kind: Kind, unique_id: impl Into<String>, heard: Instant) -> Self {
        Self {
            kind,
            name: None,
            model: None,
            unique_id: unique_id.into(),
            ids: BTreeSet::new(),
            addresses: Vec::new(),
            path: None,
            details: BTreeMap::new(),
            heard,
            trust: 0,
        }
    }

    pub fn name(mut self, name: Option<String>) -> Self {
        self.name = name.and_then(|name| clean(&name));
        self
    }

    pub fn model(mut self, model: Option<String>) -> Self {
        self.model = model.and_then(|model| clean(&model));
        self
    }

    /// It has this id, of this sort. An empty one is none.
    pub fn id(mut self, sort: &str, id: &str) -> Self {
        let id = id.trim().to_lowercase();
        if !id.is_empty() {
            self.ids.insert(format!("{sort}:{id}"));
        }
        self
    }

    /// Its hardware address, in any notation. Something else is left out, and
    /// so is one that many devices have because nobody has set it.
    pub fn mac(self, mac: Option<&str>) -> Self {
        match mac.and_then(mac_of) {
            Some(mac) => self.id("mac", &mac),
            None => self,
        }
    }

    pub fn at(mut self, addresses: Vec<SocketAddr>) -> Self {
        self.addresses = addresses;
        self
    }

    pub fn detail(mut self, key: &str, value: Option<String>) -> Self {
        if let Some(value) = value.and_then(|value| clean(&value)) {
            self.details.insert(key.to_owned(), value);
        }
        self
    }

    /// Whether it says the same as `other`, whenever that was heard.
    pub fn is_as(&self, other: &Self) -> bool {
        let heard = self.heard;
        let other = Self {
            heard,
            ..other.clone()
        };
        *self == other
    }

    pub fn ips(&self) -> impl Iterator<Item = IpAddr> {
        self.addresses.iter().map(SocketAddr::ip)
    }
}

/// The twelve digits of a hardware address, in small letters.
pub fn mac_of(text: &str) -> Option<String> {
    hex(text, 12).filter(|mac| mac != "000000000000" && mac != "ffffffffffff")
}

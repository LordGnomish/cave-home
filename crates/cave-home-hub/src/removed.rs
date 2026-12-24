// SPDX-License-Identifier: Apache-2.0
//! What is remembered of the things that an adapter has taken out of the home.
//!
//! A device can come back without one of its outputs, or without all of them:
//! while its software is renewed, or when somebody has set it up as something
//! else for a minute. What it does not have any more is taken out of the home.
//! When it has it again, the rules must still find it. So it gets back the
//! entity id it had, and the name and the room a person has given it.
//!
//! Home Assistant does the same (`deleted_entities` and `deleted_devices` in
//! `helpers/entity_registry.py` and `helpers/device_registry.py`, release
//! 2026.5.2). There it is for as long as the integration is set up that the
//! thing belongs to, and for 30 days after that. The adapters are a part of this
//! home, so nothing is forgotten after some time here, but there is a [`MOST`].
//!
//! Nothing of this is checked when the file is read, only when it is used:
//! something that cannot be is no reason for a home not to start.

use crate::storage::Identity;
use cave_home_core::{DeviceEntry, RegistryEntry};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

/// How many entities are remembered, and how many devices, the latest ones.
/// There is a limit because nothing else sets one: a device can say that it has
/// other outputs each time it connects.
const MOST: usize = 1000;

/// The things that have been taken out, in the order in which they were.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removed {
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    devices: VecDeque<RemovedDevice>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    entities: VecDeque<RemovedEntity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovedDevice {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    identifiers: BTreeSet<Identity>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    connections: BTreeSet<Identity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovedEntity {
    entity_id: String,
    platform: String,
    unique_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

impl RemovedEntity {
    pub fn entity_id(&self) -> &str {
        &self.entity_id
    }

    /// The part of its entity id behind the dot.
    pub fn object_id(&self) -> Option<&str> {
        let (_, object_id) = self.entity_id.split_once('.')?;
        Some(object_id)
    }

    fn is(&self, domain: &str, platform: &str, unique_id: &str) -> bool {
        let of = self.entity_id.split_once('.').map(|(domain, _)| domain);
        of == Some(domain) && self.platform == platform && self.unique_id == unique_id
    }
}

impl RemovedDevice {
    fn has_one_of(&self, identifiers: &[Identity], connections: &[Identity]) -> bool {
        identifiers.iter().any(|one| self.identifiers.contains(one))
            || connections.iter().any(|one| self.connections.contains(one))
    }
}

impl Removed {
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty() && self.entities.is_empty()
    }

    /// Remember `entity`, which is not in the home any more.
    pub fn note_entity(&mut self, entity: RegistryEntry) {
        let entity = RemovedEntity {
            entity_id: entity.entity_id,
            platform: entity.platform,
            unique_id: entity.unique_id,
            given_name: entity.name,
            room: entity.area_id,
        };
        note(&mut self.entities, entity);
    }

    /// Remember `device`, which is not in the home any more.
    pub fn note_device(&mut self, device: DeviceEntry) {
        let device = RemovedDevice {
            identifiers: device.identifiers,
            connections: device.connections,
            given_name: device.name_by_user,
            room: device.area_id,
        };
        note(&mut self.devices, device);
    }

    /// Whether something is remembered of this entity.
    pub fn has_entity(&self, domain: &str, platform: &str, unique_id: &str) -> bool {
        let mut entities = self.entities.iter();
        entities.any(|one| one.is(domain, platform, unique_id))
    }

    /// What is remembered of this entity. It comes into the home again, so it
    /// is not remembered any more.
    pub fn take_entity(
        &mut self,
        domain: &str,
        platform: &str,
        unique_id: &str,
    ) -> Option<RemovedEntity> {
        let is_it = |one: &RemovedEntity| one.is(domain, platform, unique_id);
        take(&mut self.entities, is_it)
    }

    /// The same for the device that is known by one of these.
    pub fn take_device(
        &mut self,
        identifiers: &[Identity],
        connections: &[Identity],
    ) -> Option<RemovedDevice> {
        let is_it = |one: &RemovedDevice| one.has_one_of(identifiers, connections);
        take(&mut self.devices, is_it)
    }

    /// The room `id` is no more. One that gets the same id later is another
    /// one.
    pub fn forget_room(&mut self, id: &str) {
        let devices = self.devices.iter_mut().map(|device| &mut device.room);
        let entities = self.entities.iter_mut().map(|entity| &mut entity.room);
        for room in devices.chain(entities) {
            room.take_if(|room| room == id);
        }
    }
}

/// Put `one` at the end of `list`, and leave out what is over the limit.
fn note<T>(list: &mut VecDeque<T>, one: T) {
    list.push_back(one);
    let too_many = list.len().saturating_sub(MOST);
    list.drain(..too_many);
}

/// Take everything out of `list` that is what is looked for. Returns what was
/// put there last.
fn take<T>(list: &mut VecDeque<T>, is_it: impl Fn(&T) -> bool) -> Option<T> {
    let all = std::mem::take(list).into_iter();
    let (mut found, others): (VecDeque<T>, _) = all.partition(is_it);
    *list = others;
    found.pop_back()
}

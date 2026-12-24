// SPDX-License-Identifier: Apache-2.0
//! What a home knows whether a device is there or not: its rooms, devices and
//! entities. It is what [`crate::storage`] keeps, and what the entities can do,
//! which [`crate::abilities`] keeps.
//!
//! The registries are those of cave-home-core. They know nothing of each
//! other, so what concerns more than one of them is here: the device of an
//! entity goes with its last entity, and a room that is removed leaves its
//! things without one. What an adapter has taken out is remembered
//! ([`crate::removed`]).

use crate::abilities::{self, Able};
use crate::removed::{Removed, RemovedEntity};
use crate::storage::{Identity, Stored, StoredDevice, StoredEntity, StoredRoom};
use crate::{Attributes, NewEntity, Refused};
use cave_home_automation::state::{split_entity_id, valid_domain};
use cave_home_core::area_registry::{AreaError, AreaUpdate};
use cave_home_core::device_registry::DeviceUpdate;
use cave_home_core::entity_registry::{EntityCreate, EntityUpdate};
use cave_home_core::util::slugify;
use cave_home_core::{
    AreaEntry, AreaRegistry, DeviceEntry, DeviceInfo, DeviceRegistry, EntityCategory,
    EntityRegistry, RegistryEntry,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The registries, and what they have no place for.
#[derive(Default)]
pub struct Known {
    pub areas: AreaRegistry,
    pub devices: DeviceRegistry,
    pub entities: EntityRegistry,
    /// What its adapter calls each entity, by entity id. The registry has the
    /// name a person gives and no other.
    names: HashMap<String, String>,
    /// What each entity can do, by entity id, if it has said anything.
    abilities: HashMap<String, Attributes>,
    /// What is not here at the moment, and what it is when it is back.
    removed: Removed,
}

impl Known {
    /// The id of the entity `new`: the one it had when it was added before, or
    /// a new one made from its name. Its device is registered as well.
    ///
    /// One that has been [set aside](Self::set_aside) has its name and its room
    /// again, and its id if nothing else has got that meanwhile.
    ///
    /// # Errors
    /// `new` is not told from other entities, or its device from other
    /// devices. Nothing has changed then.
    pub fn add(&mut self, new: NewEntity) -> Result<String, Refused> {
        let NewEntity {
            platform,
            unique_id,
            domain,
            name,
            device,
        } = new;
        if !valid_domain(&domain) {
            return Err(Refused::Domain(domain));
        }
        if platform.is_empty() || unique_id.is_empty() {
            return Err(Refused::EntityWithoutIdentity);
        }
        let device_id = match device {
            Some(device) => Some(self.add_device(&platform, device)?),
            None => None,
        };
        let is_known = self
            .entities
            .get_entity_id(&domain, &platform, &unique_id)
            .is_some();
        let before = if is_known {
            None
        } else {
            self.removed.take_entity(&domain, &platform, &unique_id)
        };
        let is_free = |before: &&RemovedEntity| self.entities.get(before.entity_id()).is_none();
        let its_own = before.as_ref().filter(is_free);
        // A person may have looked after the file, and left nothing of it.
        let object_id = its_own
            .and_then(RemovedEntity::object_id)
            .map(slugify)
            .filter(|object_id| !object_id.is_empty())
            .unwrap_or_else(|| object_id(&name, &platform, &unique_id));
        let entry = self.entities.get_or_create(
            &domain,
            &platform,
            &unique_id,
            EntityCreate {
                suggested_object_id: Some(object_id),
                device_id: device_id.clone(),
                ..EntityCreate::default()
            },
        );
        let id = entry.entity_id.clone();
        if let Some(before) = before {
            let changes = EntityUpdate {
                name: Some(given(before.given_name.as_deref())),
                area_id: Some(self.if_there(before.room)),
                ..EntityUpdate::default()
            };
            let _ = self.entities.update(&id, changes);
        }
        self.names.insert(id.clone(), name.trim().to_owned());
        if device_id.is_some() && device_id != entry.device_id {
            self.move_to_device(entry, device_id);
        }
        Ok(id)
    }

    /// Have each of `identifiers` be a device of its own. Returns whether one of
    /// them was not.
    pub fn tell_apart(&self, identifiers: &BTreeSet<Identity>) -> bool {
        let mut is_new = false;
        for device in self.devices.list() {
            let several = device.identifiers.intersection(identifiers).skip(1);
            for identifier in several {
                is_new |= self.devices.take_out(&device.id, identifier).is_some();
            }
        }
        is_new
    }

    /// Say what kind of an entity `entity_id` is: a setting, or `None` for what
    /// people use.
    pub fn set_category(&self, entity_id: &str, category: Option<EntityCategory>) {
        let changes = EntityUpdate {
            entity_category: Some(category),
            ..EntityUpdate::default()
        };
        // It is there: it has just been added.
        let _ = self.entities.update(entity_id, changes);
    }

    /// Whether this entity has been [set aside](Self::set_aside), and
    /// [`add`](Self::add) knows it.
    pub fn remembers(&self, platform: &str, domain: &str, unique_id: &str) -> bool {
        self.removed.has_entity(domain, platform, unique_id)
    }

    /// The id of the device `info` for the platform `platform`.
    ///
    /// An identifier or a connection belongs to one device. The first one in
    /// `info` that the home knows says which device this is; what belongs to
    /// another one stays there. The registry would give it to both, and could
    /// then take either of them for this device.
    fn add_device(&mut self, platform: &str, mut info: DeviceInfo) -> Result<String, Refused> {
        if info.identifiers.is_empty() && info.connections.is_empty() {
            return Err(Refused::DeviceWithoutIdentity);
        }
        // Not in what is read from the file: two devices of a home that has
        // both forms would be one, and that is a damaged file.
        for connection in &mut info.connections {
            *connection = one_connection(connection);
        }
        let known = self.device_of(&info).map(|device| device.id);
        let before = if known.is_some() {
            None
        } else {
            let (identifiers, connections) = (&info.identifiers, &info.connections);
            self.removed.take_device(identifiers, connections)
        };
        let is_free = |device: Option<String>| device.is_none() || device == known;
        info.identifiers
            .retain(|identifier| is_free(self.device_with(Some(identifier), None)));
        info.connections
            .retain(|connection| is_free(self.device_with(None, Some(connection))));
        // No device is reached through itself.
        info.via_device = info
            .via_device
            .filter(|via| known.is_none() || self.device_with(Some(via), None) != known);
        // The registry takes the suggestion for the id of a room, and would
        // take it up again for a device that a person has taken out of there.
        // Home Assistant finds or makes a room of that name, for a new device
        // only (`helpers/device_registry.py`).
        info.suggested_area = info
            .suggested_area
            .filter(|_| known.is_none() && before.is_none())
            .and_then(|name| self.area_called(name.trim()));
        let device = self
            .devices
            .get_or_create(platform, &info)
            .map_err(|_| Refused::DeviceWithoutIdentity)?;
        if let Some(before) = before {
            let changes = DeviceUpdate {
                name_by_user: Some(given(before.given_name.as_deref())),
                area_id: Some(self.if_there(before.room)),
                ..DeviceUpdate::default()
            };
            let _ = self.devices.update(&device.id, changes);
        }
        Ok(device.id)
    }

    /// `room`, unless there is no such room any more.
    fn if_there(&self, room: Option<String>) -> Option<String> {
        room.filter(|id| self.areas.get(id).is_some())
    }

    /// The device that the home takes `info` for: the first of its identifiers
    /// that is known says which one, and then the first of its connections.
    pub fn device_of(&self, info: &DeviceInfo) -> Option<DeviceEntry> {
        let identifiers = info.identifiers.iter();
        let connections = info.connections.iter().map(one_connection);
        let device = |identifiers: BTreeSet<Identity>, connections: BTreeSet<Identity>| {
            self.devices.get_device(&identifiers, &connections)
        };
        identifiers
            .map(|one| device(BTreeSet::from([one.clone()]), BTreeSet::new()))
            .chain(connections.map(|one| device(BTreeSet::new(), BTreeSet::from([one]))))
            .find_map(|device| device)
    }

    /// The id of the device with this identifier or this connection.
    fn device_with(
        &self,
        identifier: Option<&Identity>,
        connection: Option<&Identity>,
    ) -> Option<String> {
        let one = |identity: Option<&Identity>| -> BTreeSet<Identity> {
            identity.into_iter().cloned().collect()
        };
        let device = self
            .devices
            .get_device(&one(identifier), &one(connection))?;
        Some(device.id)
    }

    /// The id of the room called `name`, which is made if it is not there.
    fn area_called(&self, name: &str) -> Option<String> {
        let area = self
            .areas
            .get_by_name(name)
            .or_else(|| self.areas.create(name).ok())?;
        Some(area.id)
    }

    /// Have the entity `entry` belong to the device `device_id`. The registry
    /// can only set that when it makes an entry, so this makes it anew.
    fn move_to_device(&self, entry: RegistryEntry, device_id: Option<String>) {
        let before = entry.device_id.clone();
        let _ = self.entities.remove(&entry.entity_id);
        self.put(&RegistryEntry { device_id, ..entry });
        if let Some(device) = before {
            let _ = self.remove_device_if_empty(&device);
        }
    }

    /// Register `entry` under the id it has. Returns the one it got.
    fn put(&self, entry: &RegistryEntry) -> String {
        let object_id = entry
            .entity_id
            .split_once('.')
            .map(|(_, object_id)| object_id.to_owned());
        let made = self.entities.get_or_create(
            &entry.domain,
            &entry.platform,
            &entry.unique_id,
            EntityCreate {
                suggested_object_id: object_id,
                device_id: entry.device_id.clone(),
                ..EntityCreate::default()
            },
        );
        let changes = EntityUpdate {
            name: Some(entry.name.clone()),
            area_id: Some(entry.area_id.clone()),
            entity_category: Some(entry.entity_category),
            ..EntityUpdate::default()
        };
        let _ = self.entities.update(&made.entity_id, changes);
        made.entity_id
    }

    /// Remove the entity `entity_id` for good, and its device if that was the
    /// last one.
    ///
    /// # Errors
    /// There is no such entity.
    pub fn remove(&mut self, entity_id: &str) -> Result<(), Refused> {
        self.take_out(entity_id).map(drop)
    }

    /// The same for one that may come back. [`add`](Self::add) knows it then,
    /// and its device.
    ///
    /// # Errors
    /// There is no such entity.
    pub fn set_aside(&mut self, entity_id: &str) -> Result<(), Refused> {
        let (entity, device) = self.take_out(entity_id)?;
        self.removed.note_entity(entity);
        if let Some(device) = device {
            self.removed.note_device(device);
        }
        Ok(())
    }

    /// Take the entity `entity_id` out, and its device if that was the last
    /// one. Returns both.
    fn take_out(
        &mut self,
        entity_id: &str,
    ) -> Result<(RegistryEntry, Option<DeviceEntry>), Refused> {
        let entity = self
            .entities
            .remove(entity_id)
            .ok_or_else(|| Refused::NoEntity(entity_id.to_owned()))?;
        self.names.remove(entity_id);
        self.abilities.remove(entity_id);
        let device = entity.device_id.as_deref();
        let device = device.and_then(|device| self.remove_device_if_empty(device));
        Ok((entity, device))
    }

    fn remove_device_if_empty(&self, device_id: &str) -> Option<DeviceEntry> {
        let is_empty = self.entities.entities_for_device(device_id).is_empty();
        is_empty.then(|| self.devices.remove(device_id)).flatten()
    }

    /// What a person sees as the name of `entity_id`: the one a person has
    /// given, or the one of its adapter. `None` if there is neither.
    pub fn name(&self, entity_id: &str) -> Option<String> {
        let given = self.entities.get(entity_id)?.name;
        given.or_else(|| {
            self.names
                .get(entity_id)
                .filter(|name| !name.is_empty())
                .cloned()
        })
    }

    /// The name of `entity_id` from its adapter alone, whatever a person calls it.
    pub fn own_name(&self, entity_id: &str) -> Option<String> {
        self.names.get(entity_id).cloned()
    }

    /// What the entity `entity_id` can do, as it has said last.
    pub fn abilities(&self, entity_id: &str) -> Attributes {
        self.abilities.get(entity_id).cloned().unwrap_or_default()
    }

    /// Have `abilities` as what the entity `entity_id` can do.
    pub fn set_abilities(&mut self, entity_id: &str, abilities: Attributes) {
        if abilities.is_empty() {
            self.abilities.remove(entity_id);
        } else {
            self.abilities.insert(entity_id.to_owned(), abilities);
        }
    }

    /// Have a person's `name` for the entity `entity_id`, or none.
    ///
    /// # Errors
    /// There is no such entity.
    pub fn rename_entity(
        &self,
        entity_id: &str,
        name: Option<&str>,
    ) -> Result<RegistryEntry, Refused> {
        self.update_entity(
            entity_id,
            EntityUpdate {
                name: Some(given(name)),
                ..EntityUpdate::default()
            },
        )
    }

    /// Have the entity `entity_id` in the room `area_id`, or in none of its
    /// own.
    ///
    /// # Errors
    /// There is no such entity, or no such room.
    pub fn place_entity(
        &self,
        entity_id: &str,
        area_id: Option<&str>,
    ) -> Result<RegistryEntry, Refused> {
        self.update_entity(
            entity_id,
            EntityUpdate {
                area_id: Some(self.existing(area_id)?),
                ..EntityUpdate::default()
            },
        )
    }

    fn update_entity(
        &self,
        entity_id: &str,
        changes: EntityUpdate,
    ) -> Result<RegistryEntry, Refused> {
        self.entities
            .update(entity_id, changes)
            .map_err(|_| Refused::NoEntity(entity_id.to_owned()))
    }

    /// Have a person's `name` for the device `device_id`, or none.
    ///
    /// # Errors
    /// There is no such device.
    pub fn rename_device(
        &self,
        device_id: &str,
        name: Option<&str>,
    ) -> Result<DeviceEntry, Refused> {
        self.update_device(
            device_id,
            DeviceUpdate {
                name_by_user: Some(given(name)),
                ..DeviceUpdate::default()
            },
        )
    }

    /// Have the device `device_id` in the room `area_id`, or in none.
    ///
    /// # Errors
    /// There is no such device, or no such room.
    pub fn place_device(
        &self,
        device_id: &str,
        area_id: Option<&str>,
    ) -> Result<DeviceEntry, Refused> {
        self.update_device(
            device_id,
            DeviceUpdate {
                area_id: Some(self.existing(area_id)?),
                ..DeviceUpdate::default()
            },
        )
    }

    fn update_device(
        &self,
        device_id: &str,
        changes: DeviceUpdate,
    ) -> Result<DeviceEntry, Refused> {
        self.devices
            .update(device_id, changes)
            .map_err(|_| Refused::NoDevice(device_id.to_owned()))
    }

    /// `area_id`, which is to be that of a room there is.
    fn existing(&self, area_id: Option<&str>) -> Result<Option<String>, Refused> {
        match area_id {
            Some(id) if self.areas.get(id).is_none() => Err(Refused::NoRoom(id.to_owned())),
            id => Ok(id.map(str::to_owned)),
        }
    }

    /// Where `entity_id` is: in its own room, or in that of its device.
    pub fn area_of(&self, entity_id: &str) -> Option<AreaEntry> {
        let entity = self.entities.get(entity_id)?;
        let area_id = entity
            .area_id
            .or_else(|| self.devices.get(&entity.device_id?)?.area_id)?;
        self.areas.get(&area_id)
    }

    /// Make a room.
    ///
    /// # Errors
    /// `name` is none, or that of another room.
    pub fn create_area(&self, name: &str) -> Result<AreaEntry, Refused> {
        self.areas.create(name.trim()).map_err(refused_area)
    }

    /// Give the room `id` another name. It keeps its id.
    ///
    /// # Errors
    /// There is no such room; `name` is none, or that of another room.
    pub fn rename_area(&self, id: &str, name: &str) -> Result<AreaEntry, Refused> {
        self.areas.update(id, called(name)).map_err(refused_area)
    }

    /// Remove the room `id`. What was in it is in no room then.
    ///
    /// # Errors
    /// There is no such room.
    pub fn remove_area(&mut self, id: &str) -> Result<(), Refused> {
        self.areas
            .delete(id)
            .ok_or_else(|| Refused::NoRoom(id.to_owned()))?;
        for device in self.devices.devices_for_area(id) {
            self.place_device(&device.id, None)?;
        }
        for entity in self.entities.list() {
            if entity.area_id.as_deref() == Some(id) {
                self.place_entity(&entity.entity_id, None)?;
            }
        }
        self.removed.forget_room(id);
        Ok(())
    }

    /// All of it, for the file.
    pub fn to_stored(&self) -> Stored {
        let rooms = self
            .areas
            .list()
            .into_iter()
            .map(|area| StoredRoom {
                id: area.id,
                name: area.name,
            })
            .collect();
        // By device id, and `None` for those that belong to no device.
        let mut entities: BTreeMap<Option<String>, Vec<StoredEntity>> = BTreeMap::new();
        for entity in self.entities.list() {
            let name = self
                .names
                .get(&entity.entity_id)
                .cloned()
                .unwrap_or_default();
            entities
                .entry(entity.device_id)
                .or_default()
                .push(StoredEntity {
                    entity_id: entity.entity_id,
                    platform: entity.platform,
                    unique_id: entity.unique_id,
                    name,
                    given_name: entity.name,
                    room: entity.area_id,
                });
        }
        let mut devices: Vec<StoredDevice> = self
            .devices
            .list()
            .into_iter()
            .map(|device| {
                let via = device.via_device_id.and_then(|id| self.devices.get(&id));
                StoredDevice {
                    identifiers: device.identifiers,
                    connections: device.connections,
                    platforms: device.config_entries,
                    name: device.name,
                    given_name: device.name_by_user,
                    manufacturer: device.manufacturer,
                    model: device.model,
                    sw_version: device.sw_version,
                    hw_version: device.hw_version,
                    serial_number: device.serial_number,
                    via: via.and_then(|parent| parent.identifiers.first().cloned()),
                    room: device.area_id,
                    entities: entities.remove(&Some(device.id)).unwrap_or_default(),
                }
            })
            .collect();
        // Not in the order of their ids, which are others at each start.
        devices.sort_by(|a, b| {
            (&a.identifiers, &a.connections).cmp(&(&b.identifiers, &b.connections))
        });
        let entities = entities.remove(&None).unwrap_or_default();
        Stored::new(rooms, devices, entities, self.removed.clone())
    }

    /// What the entities can do, for the file.
    pub fn able(&self) -> Vec<Able> {
        let entities = self.entities.list().into_iter();
        let able = entities.filter_map(|entity| {
            let can = self.abilities.get(&entity.entity_id)?.clone();
            Some(Able {
                platform: entity.platform,
                domain: entity.domain,
                unique_id: entity.unique_id,
                can,
            })
        });
        able.collect()
    }

    /// Take up what the file says about the entities there are.
    pub fn take_up(&mut self, able: &[Able]) {
        for one in able {
            let id = self
                .entities
                .get_entity_id(&one.domain, &one.platform, &one.unique_id);
            if let Some(id) = id {
                self.set_abilities(&id, abilities::of(&one.domain, &one.can));
            }
        }
    }

    /// What `stored` says, `None` if it says something a home does not know:
    /// a thing twice, an id that is none, a room or a device that is not
    /// there.
    pub fn from_stored(stored: &Stored) -> Option<Self> {
        let mut known = Self {
            areas: areas_from(&stored.rooms)?,
            removed: stored.removed.clone(),
            ..Self::default()
        };
        let mut ids = Vec::with_capacity(stored.devices.len());
        for device in &stored.devices {
            ids.push(known.put_device(device)?);
        }
        if known.devices.list().len() != stored.devices.len() {
            // The registry took two of them for one.
            return None;
        }
        for (device, id) in stored.devices.iter().zip(&ids) {
            // Every device is there by now, also the one this one is behind.
            known.put_behind(device, id)?;
            for entity in &device.entities {
                known.put_entity(entity, Some(id))?;
            }
        }
        for entity in &stored.entities {
            known.put_entity(entity, None)?;
        }
        Some(known)
    }

    /// Register the device `stored`. Returns its id, which is a new one.
    fn put_device(&self, stored: &StoredDevice) -> Option<String> {
        let info = DeviceInfo {
            manufacturer: stored.manufacturer.clone(),
            model: stored.model.clone(),
            name: stored.name.clone(),
            sw_version: stored.sw_version.clone(),
            hw_version: stored.hw_version.clone(),
            serial_number: stored.serial_number.clone(),
            ..identity(stored)
        };
        let mut id = None;
        for platform in &stored.platforms {
            id = Some(self.devices.get_or_create(platform, &info).ok()?.id);
        }
        let id = id?;
        self.rename_device(&id, stored.given_name.as_deref()).ok()?;
        self.place_device(&id, stored.room.as_deref()).ok()?;
        Some(id)
    }

    /// Have the device `stored`, whose id is `id`, behind the one it is
    /// reached through, if there is one.
    fn put_behind(&self, stored: &StoredDevice, id: &str) -> Option<()> {
        if stored.via.is_none() {
            return Some(());
        }
        let info = DeviceInfo {
            via_device: stored.via.clone(),
            ..identity(stored)
        };
        let device = self
            .devices
            .get_or_create(stored.platforms.first()?, &info)
            .ok()?;
        (device.via_device_id? != id).then_some(())
    }

    /// Register the entity `stored` under its id.
    fn put_entity(&mut self, stored: &StoredEntity, device_id: Option<&String>) -> Option<()> {
        let StoredEntity {
            entity_id,
            platform,
            unique_id,
            ..
        } = stored;
        let (domain, _) = split_entity_id(entity_id).ok()?;
        if !valid_domain(&domain) || platform.is_empty() || unique_id.is_empty() {
            return None;
        }
        if self
            .entities
            .get_entity_id(&domain, platform, unique_id)
            .is_some()
        {
            return None;
        }
        let made = self.put(&RegistryEntry {
            entity_id: entity_id.clone(),
            unique_id: unique_id.clone(),
            platform: platform.clone(),
            domain,
            device_id: device_id.cloned(),
            area_id: self.existing(stored.room.as_deref()).ok()?,
            disabled_by: None,
            hidden_by: None,
            entity_category: None,
            name: given(stored.given_name.as_deref()),
            icon: None,
        });
        // Another id: this one is taken, or none that the registry gives.
        if made != *entity_id {
            return None;
        }
        self.names.insert(made, stored.name.clone());
        Some(())
    }
}

/// `connection` as the home keeps it.
fn one_connection((kind, address): &Identity) -> Identity {
    let address = if kind == "mac" {
        in_one_form(address)
    } else {
        address.clone()
    };
    (kind.clone(), address)
}

/// An address in the network as `00:00:5e:00:53:01`, if it is written in one of the
/// usual ways: with colons, with hyphens, with two dots or without any of them
/// (`format_mac`, `helpers/device_registry.py`). Any other stays as it is.
fn in_one_form(address: &str) -> String {
    let has = |sign: char, count: usize, length: usize| {
        address.len() == length && address.matches(sign).count() == count
    };
    if has(':', 5, 17) {
        return address.to_ascii_lowercase();
    }
    let digits = if has('-', 5, 17) {
        address.replace('-', "")
    } else if has('.', 2, 14) {
        address.replace('.', "")
    } else {
        address.to_owned()
    };
    if digits.len() != 12 || !digits.is_ascii() {
        return address.to_owned();
    }
    let digits: Vec<char> = digits.to_ascii_lowercase().chars().collect();
    let pairs = digits.chunks(2).map(|pair| pair.iter().collect::<String>());
    pairs.collect::<Vec<_>>().join(":")
}

/// What the registry finds the device `stored` by.
fn identity(stored: &StoredDevice) -> DeviceInfo {
    DeviceInfo {
        identifiers: stored.identifiers.iter().cloned().collect(),
        connections: stored.connections.iter().cloned().collect(),
        ..DeviceInfo::default()
    }
}

/// The rooms `stored`, each under its id. `None` if two have one id, or one
/// has no id or no name.
///
/// Two of them may have one name: which names are one may have changed since
/// they were written down, and a home does not stay out of use for that.
fn areas_from(stored: &[StoredRoom]) -> Option<AreaRegistry> {
    let areas = AreaRegistry::new();
    let all_there = stored.iter().all(|room| {
        areas.restore(AreaEntry {
            id: room.id.clone(),
            name: room.name.trim().to_owned(),
            ..AreaEntry::default()
        })
    });
    all_there.then_some(areas)
}

/// The part of an entity id behind the dot, for one that is new: from its
/// name, or from its platform and its unique id when the name has no letter
/// and no digit that an id may have. That is what Home Assistant does
/// (`helpers/entity_registry.py`, `util/__init__.py`).
pub fn object_id(name: &str, platform: &str, unique_id: &str) -> String {
    [name, &format!("{platform} {unique_id}")]
        .into_iter()
        .map(slugify)
        .find(|slug| !slug.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// A name as a person has typed it, `None` if there is nothing in it.
fn given(name: Option<&str>) -> Option<String> {
    name.map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The change that gives a room the name `name`.
fn called(name: &str) -> AreaUpdate {
    AreaUpdate {
        name: Some(name.trim().to_owned()),
        ..AreaUpdate::default()
    }
}

fn refused_area(error: AreaError) -> Refused {
    match error {
        AreaError::DuplicateName(name) => Refused::RoomExists(name),
        AreaError::UnknownId(id) => Refused::NoRoom(id),
        AreaError::EmptyName => Refused::RoomWithoutName,
    }
}

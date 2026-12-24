// SPDX-License-Identifier: Apache-2.0
//! The home for those who look at it, and who give names and rooms.

use crate::Refused;
use crate::home::Inner;
use cave_home_automation::State;
use cave_home_core::{AreaEntry, DeviceEntry, RegistryEntry};
use std::collections::BTreeSet;

/// The states of the entities ([`Home::states`](crate::Home::states)): to
/// read, because only a device says what its state is
/// ([`Home::report`](crate::Home::report)).
///
/// Every entity the home knows has one. A device that cannot be reached is
/// `unavailable`, one that has not reported yet `unknown`.
#[derive(Clone, Copy)]
pub struct States<'a>(pub(crate) &'a Inner);

impl States<'_> {
    /// The state of `entity_id`. What a person calls the entity is its
    /// [`State::name`].
    #[must_use]
    pub fn get(&self, entity_id: &str) -> Option<State> {
        self.0.states.get(entity_id)
    }

    /// Whether `entity_id` is in `state`.
    #[must_use]
    pub fn is_state(&self, entity_id: &str, state: &str) -> bool {
        self.0.states.is_state(entity_id, state)
    }

    /// All states, or those of the entities of `domain`, in the order of their
    /// ids.
    #[must_use]
    pub fn all(&self, domain: Option<&str>) -> Vec<State> {
        let mut states = self.0.states.all(domain);
        states.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        states
    }
}

/// The entities the home knows ([`Home::entities`](crate::Home::entities)),
/// also those that are not available.
///
/// An entry says what a person has decided: its `name` is the one a person has
/// given, `None` for that of the device. The name to show is in the state.
#[derive(Clone, Copy)]
pub struct Entities<'a>(pub(crate) &'a Inner);

impl Entities<'_> {
    /// All of them, in the order of their ids.
    #[must_use]
    pub fn list(&self) -> Vec<RegistryEntry> {
        self.0.known.read().entities.list()
    }

    #[must_use]
    pub fn get(&self, entity_id: &str) -> Option<RegistryEntry> {
        self.0.known.read().entities.get(entity_id)
    }

    /// The room `entity_id` is in: its own, or that of its device.
    #[must_use]
    pub fn area_of(&self, entity_id: &str) -> Option<AreaEntry> {
        self.0.known.read().area_of(entity_id)
    }

    /// Call `entity_id` by `name`, or by the name of its device with `None`.
    /// Its id stays: automations go by that.
    ///
    /// # Errors
    /// [`Refused::NoEntity`]
    pub fn rename(&self, entity_id: &str, name: Option<&str>) -> Result<RegistryEntry, Refused> {
        let _turn = self.0.turn()?;
        let entity = self.0.known.write().rename_entity(entity_id, name)?;
        self.0.has_changed();
        self.0.show_name(entity_id);
        Ok(entity)
    }

    /// Have `entity_id` in the room `area_id`, or with `None` where its device
    /// is.
    ///
    /// # Errors
    /// [`Refused::NoEntity`], [`Refused::NoRoom`]
    pub fn set_area(
        &self,
        entity_id: &str,
        area_id: Option<&str>,
    ) -> Result<RegistryEntry, Refused> {
        let _turn = self.0.turn()?;
        let entity = self.0.known.write().place_entity(entity_id, area_id)?;
        self.0.has_changed();
        Ok(entity)
    }
}

/// The devices the home knows ([`Home::devices`](crate::Home::devices)).
///
/// The id of a device is for one run of the program: each start gives new
/// ones. What a device is known by for ever are its `identifiers`.
#[derive(Clone, Copy)]
pub struct Devices<'a>(pub(crate) &'a Inner);

impl Devices<'_> {
    /// All of them, in the order of their ids.
    #[must_use]
    pub fn list(&self) -> Vec<DeviceEntry> {
        self.0.known.read().devices.list()
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<DeviceEntry> {
        self.0.known.read().devices.get(id)
    }

    /// Call the device `id` by `name`, or with `None` what it calls itself.
    /// Its entities have names of their own.
    ///
    /// # Errors
    /// [`Refused::NoDevice`]
    pub fn rename(&self, id: &str, name: Option<&str>) -> Result<DeviceEntry, Refused> {
        let _turn = self.0.turn()?;
        let device = self.0.known.write().rename_device(id, name)?;
        self.0.has_changed();
        Ok(device)
    }

    /// Have the device `id` in the room `area_id`, or in none, and with it its
    /// entities that have no room of their own.
    ///
    /// # Errors
    /// [`Refused::NoDevice`], [`Refused::NoRoom`]
    pub fn set_area(&self, id: &str, area_id: Option<&str>) -> Result<DeviceEntry, Refused> {
        let _turn = self.0.turn()?;
        let device = self.0.known.write().place_device(id, area_id)?;
        self.0.has_changed();
        Ok(device)
    }

    /// Have each of `identifiers` be a device of its own. If a home has taken
    /// several of them for one device, the first one keeps it, and the others are
    /// new devices in the same room. What belongs to them goes there when its
    /// adapter adds it the next time.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn tell_apart(&self, identifiers: &BTreeSet<(String, String)>) -> Result<(), Refused> {
        let _turn = self.0.turn()?;
        if self.0.known.read().tell_apart(identifiers) {
            self.0.has_changed();
        }
        Ok(())
    }
}

/// The rooms of the home ([`Home::areas`](crate::Home::areas)).
#[derive(Clone, Copy)]
pub struct Areas<'a>(pub(crate) &'a Inner);

impl Areas<'_> {
    /// All of them, in the order of their ids.
    #[must_use]
    pub fn list(&self) -> Vec<AreaEntry> {
        self.0.known.read().areas.list()
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<AreaEntry> {
        self.0.known.read().areas.get(id)
    }

    /// The room called `name`, in large letters or small ones and whatever the
    /// spaces in it. A rule and a call go by its `id`, which stays when somebody
    /// changes the name.
    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<AreaEntry> {
        self.0.known.read().areas.get_by_name(name)
    }

    /// Make a room. Its id comes from `name` and stays when the room is
    /// renamed.
    ///
    /// # Errors
    /// [`Refused::RoomWithoutName`], [`Refused::RoomExists`]
    pub fn create(&self, name: &str) -> Result<AreaEntry, Refused> {
        let _turn = self.0.turn()?;
        let area = self.0.known.write().create_area(name)?;
        self.0.has_changed();
        Ok(area)
    }

    /// Give the room `id` another name.
    ///
    /// # Errors
    /// [`Refused::NoRoom`], [`Refused::RoomWithoutName`],
    /// [`Refused::RoomExists`]
    pub fn rename(&self, id: &str, name: &str) -> Result<AreaEntry, Refused> {
        let _turn = self.0.turn()?;
        let area = self.0.known.write().rename_area(id, name)?;
        self.0.has_changed();
        Ok(area)
    }

    /// Have `names` as what the room `id` is called as well, in the place of
    /// those from before. An empty one is left out.
    ///
    /// They are for a wish in words. [`by_name`](Self::by_name) does not go by
    /// them.
    ///
    /// # Errors
    /// [`Refused::NoRoom`]
    pub fn set_other_names<'n>(
        &self,
        id: &str,
        names: impl IntoIterator<Item = &'n str>,
    ) -> Result<AreaEntry, Refused> {
        let _turn = self.0.turn()?;
        let area = self.0.known.write().name_area_as_well(id, names)?;
        self.0.has_changed();
        Ok(area)
    }

    /// Remove the room `id`. What was in it is in no room then.
    ///
    /// # Errors
    /// [`Refused::NoRoom`]
    pub fn remove(&self, id: &str) -> Result<(), Refused> {
        let _turn = self.0.turn()?;
        self.0.known.write().remove_area(id)?;
        self.0.has_changed();
        Ok(())
    }
}

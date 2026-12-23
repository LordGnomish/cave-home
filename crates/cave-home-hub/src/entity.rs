// SPDX-License-Identifier: Apache-2.0
//! What the adapter of a device family says about its entities.

use crate::home::Inner;
use crate::{Attributes, Control, Home, Refused};
use cave_home_automation::state::{STATE_UNAVAILABLE, STATE_UNKNOWN};
use cave_home_core::DeviceInfo;
use cave_home_core::entity::ATTR_FRIENDLY_NAME;
use serde_json::Value;
use std::sync::Arc;

/// The attribute of an entity that is known from before and has not been
/// added yet (`ATTR_RESTORED`, `const.py`, release 2026.5.2).
const ATTR_RESTORED: &str = "restored";

/// One thing a device does or tells, as its adapter describes it: a lamp, one
/// of two outlets, a temperature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEntity {
    /// The device family, `tasmota` say: always the same for one adapter.
    pub platform: String,
    /// What the adapter tells this one by from all others of its platform and
    /// domain. It is for ever, so it cannot be a name, nor an address that
    /// may change.
    pub unique_id: String,
    /// What it is, in the words of Home Assistant: `light`, `switch`,
    /// `binary_sensor`.
    pub domain: String,
    /// What the device calls it. A person may call it something else.
    pub name: String,
    /// The device it belongs to, if there is something to say about it. One
    /// that shares an identifier or a connection with a device the home knows
    /// is that device.
    pub device: Option<DeviceInfo>,
}

/// The way to an entity, and what is remembered of it.
#[derive(Clone)]
pub struct Adapter {
    /// `None` if it takes no commands.
    pub control: Option<Arc<dyn Control>>,
    /// Whether it was closing when it last moved. A toggle moves it the other
    /// way then.
    pub was_closing: bool,
}

impl Home {
    /// Add `entity`. Returns its entity id, `light.reading_lamp` say: from now
    /// on, and after every restart, the same for this platform, domain and
    /// unique id.
    ///
    /// The state of the entity is `unknown` until the first
    /// [`report`](Self::report). `control` is the way to its device; without
    /// one, for a sensor say, no service can ask it for anything.
    ///
    /// Adding it again brings what has changed about it, a new name or
    /// `control`, and leaves its state as it is.
    ///
    /// # Errors
    /// There is no telling this entity from others, or its device from other
    /// devices, or its domain is none.
    pub fn add_entity(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
    ) -> Result<String, Refused> {
        let home = &*self.inner;
        let _turn = home.turn()?;
        let id = home.known.write().add(entity)?;
        home.has_changed();
        // Dropped at the end and not under the lock: it is code of the adapter.
        let before = {
            let mut adapters = home.adapters.lock();
            let was_closing = adapters.get(&id).is_some_and(|before| before.was_closing);
            let adapter = Adapter {
                control,
                was_closing,
            };
            adapters.insert(id.clone(), adapter)
        };
        if before.is_some() {
            home.show_name(&id);
        } else {
            home.write(&id, STATE_UNKNOWN, Attributes::new());
        }
        Ok(id)
    }

    /// Write down what the device has reported: `state`, `on` say, and all of
    /// its `attributes`. Those that are left out are gone.
    ///
    /// Only a device says what its state is. An adapter does not report what
    /// it has just asked the device for. As a report comes from the device,
    /// the entity is available from then on.
    ///
    /// # Errors
    /// [`Refused::NotAdded`]
    pub fn report(
        &self,
        entity_id: &str,
        state: &str,
        attributes: Attributes,
    ) -> Result<(), Refused> {
        let _turn = self.inner.turn()?;
        self.inner.added(entity_id)?;
        if let "opening" | "closing" = state {
            let mut adapters = self.inner.adapters.lock();
            if let Some(adapter) = adapters.get_mut(entity_id) {
                adapter.was_closing = state == "closing";
            }
        }
        self.inner.write(entity_id, state, attributes);
        Ok(())
    }

    /// Say whether the device can be reached.
    ///
    /// One that cannot is `unavailable`, and no service asks it for anything.
    /// When it is back it is `unknown` until it reports: it may have been
    /// switched at the wall in the meantime.
    ///
    /// # Errors
    /// [`Refused::NotAdded`]
    pub fn set_available(&self, entity_id: &str, available: bool) -> Result<(), Refused> {
        let _turn = self.inner.turn()?;
        self.inner.added(entity_id)?;
        if self.inner.is_available(entity_id) != available {
            let state = if available {
                STATE_UNKNOWN
            } else {
                STATE_UNAVAILABLE
            };
            self.inner.write(entity_id, state, Attributes::new());
        }
        Ok(())
    }

    /// Remove an entity for good: its state, its id, its name and its room,
    /// and its device if that has no other. This is for a device that has left
    /// the home, not for one that cannot be reached.
    ///
    /// # Errors
    /// [`Refused::NoEntity`]
    pub fn remove_entity(&self, entity_id: &str) -> Result<(), Refused> {
        let home = &*self.inner;
        let _turn = home.turn()?;
        home.known.write().remove(entity_id)?;
        home.has_changed();
        let _control = home.adapters.lock().remove(entity_id);
        home.states.async_remove(entity_id, None);
        Ok(())
    }
}

impl Inner {
    /// Give every entity the home knows from before a state: `unavailable`, as
    /// Home Assistant does (`RegistryEntry.write_unavailable_state`,
    /// `helpers/entity_registry.py`, release 2026.5.2).
    pub fn show_known(&self) {
        let entities = self.known.read().entities.list();
        for entity in entities {
            let restored = Attributes::from([(ATTR_RESTORED.to_owned(), Value::Bool(true))]);
            self.write(&entity.entity_id, STATE_UNAVAILABLE, restored);
        }
    }

    fn added(&self, entity_id: &str) -> Result<(), Refused> {
        if self.adapters.lock().contains_key(entity_id) {
            Ok(())
        } else {
            Err(Refused::NotAdded(entity_id.to_owned()))
        }
    }

    pub fn is_available(&self, entity_id: &str) -> bool {
        !self.states.is_state(entity_id, STATE_UNAVAILABLE)
    }

    /// Have the name of `entity_id` in its state, and the rest of it as it is.
    pub fn show_name(&self, entity_id: &str) {
        let Some(state) = self.states.get(entity_id) else {
            return;
        };
        let shown = state
            .attributes
            .get(ATTR_FRIENDLY_NAME)
            .and_then(Value::as_str);
        if shown != self.known.read().name(entity_id).as_deref() {
            self.write(entity_id, &state.state, state.attributes);
        }
    }

    /// Write a state. The name in it is the one of the home, whatever the
    /// device says.
    fn write(&self, entity_id: &str, state: &str, mut attributes: Attributes) {
        let name = self.known.read().name(entity_id);
        match name {
            Some(name) => attributes.insert(ATTR_FRIENDLY_NAME.to_owned(), Value::String(name)),
            None => attributes.remove(ATTR_FRIENDLY_NAME),
        };
        // A state that is too long becomes `unknown` in there. The only error
        // is an id that is none, and the registry gives none of those.
        let written =
            self.states
                .async_set_internal(entity_id, state.to_owned(), attributes, false, None);
        if let Err(error) = written {
            tracing::error!(target: "cave_home_hub", "{error}");
        }
    }
}

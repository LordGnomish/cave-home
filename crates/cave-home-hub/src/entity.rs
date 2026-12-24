// SPDX-License-Identifier: Apache-2.0
//! What the adapter of a device family says about its entities.

use crate::home::Inner;
use crate::known::Known;
use crate::{Attributes, Control, Home, Refused, abilities};
use cave_home_automation::state::{STATE_UNAVAILABLE, STATE_UNKNOWN};
use cave_home_core::entity::ATTR_FRIENDLY_NAME;
use cave_home_core::{DeviceInfo, EntityCategory};
use serde_json::Value;
use std::sync::Arc;

/// The attribute of an entity that is known from before and has not been
/// added yet (`ATTR_RESTORED`, `const.py`).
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

/// An entity that an adapter has added ([`Home::add`]), and the way to say what
/// its device says.
///
/// It stands for the thing with its platform, domain and unique id, and not for
/// an entity id. A person can remove the entity from the home, and the id can
/// then be given to something else, of another adapter or of the same one. This
/// one does not speak for that: everything is refused with
/// [`Refused::Removed`] until the thing itself is added again.
///
/// Dropping it changes nothing in the home.
#[derive(Debug, Clone)]
pub struct OwnEntity {
    home: Home,
    platform: String,
    domain: String,
    unique_id: String,
    /// The entity id it had when it was added, for whoever reads that it is
    /// gone.
    id_then: String,
}

impl OwnEntity {
    /// Its entity id, `light.reading_lamp` say, `None` if somebody has removed
    /// it.
    #[must_use]
    pub fn id(&self) -> Option<String> {
        let known = self.home.inner.known.read();
        let (domain, platform) = (&self.domain, &self.platform);
        known
            .entities
            .get_entity_id(domain, platform, &self.unique_id)
    }

    #[must_use]
    pub fn domain(&self) -> &str {
        &self.domain
    }

    #[must_use]
    pub fn unique_id(&self) -> &str {
        &self.unique_id
    }

    /// What its device calls it, as its adapter has said last, also before the
    /// last start. A person may call it something else. `None` if somebody has
    /// removed it.
    #[must_use]
    pub fn name(&self) -> Option<String> {
        let id = self.id()?;
        self.home.inner.known.read().own_name(&id)
    }

    /// Write down what the device has reported: `state`, `on` say, and all of
    /// its `attributes`. Those that are left out are gone, also those that say
    /// what it can do ([`feature`](crate::feature)). So an adapter that does not
    /// know how its device is reports `unknown` together with them.
    ///
    /// Only a device says what its state is. An adapter does not report what
    /// it has just asked the device for. As a report comes from the device,
    /// the entity is available from then on.
    ///
    /// # Errors
    /// [`Refused::Removed`], or [`Refused::NotAdded`] for one from before the
    /// last start.
    pub fn report(&self, state: &str, attributes: Attributes) -> Result<(), Refused> {
        self.with_id(|id| self.home.report(id, state, attributes))
    }

    /// Say whether the device can be reached.
    ///
    /// One that cannot is `unavailable`, and no service asks it for anything.
    /// When it is back it is `unknown` until it reports: it may have been
    /// switched at the wall in the meantime. What it can do
    /// ([`feature`](crate::feature)) is known all the time.
    ///
    /// # Errors
    /// As for [`report`](Self::report).
    pub fn set_available(&self, available: bool) -> Result<(), Refused> {
        self.with_id(|id| self.home.set_available(id, available))
    }

    /// Take it out of the home, and its device if that has no other entity.
    /// This is for something that a device does not have any more, not for a
    /// device that cannot be reached.
    ///
    /// The home remembers it, because an adapter can be wrong about that, or
    /// right for a minute only: while the software of a lamp is renewed the
    /// lamp may say that it has no light. When it is [added](Home::add) again,
    /// it has its id, and the name and the room a person has given it; so has
    /// its device. If something else has got its id meanwhile, it gets another
    /// one.
    ///
    /// # Errors
    /// [`Refused::Removed`]: somebody has done that already.
    pub fn remove(&self) -> Result<(), Refused> {
        self.with_id(|id| self.home.take_out(id, Known::set_aside))
    }

    /// Take it out of the home for good, with nothing of it remembered.
    ///
    /// This is for something whose unique id another thing may get: a bridge can
    /// give the number of a lamp that has left it to the next one, and that is
    /// not to have the name, the room and the rules of the first.
    ///
    /// # Errors
    /// As for [`remove`](Self::remove).
    pub fn forget(&self) -> Result<(), Refused> {
        self.with_id(|id| self.home.remove_entity(id))
    }

    /// Do `what` with its entity id, which nobody changes meanwhile.
    fn with_id(&self, what: impl FnOnce(&str) -> Result<(), Refused>) -> Result<(), Refused> {
        let _turn = self.home.inner.turn()?;
        let id = self.id();
        what(&id.ok_or_else(|| Refused::Removed(self.id_then.clone()))?)
    }
}

/// The way to an entity, and what is remembered of it.
#[derive(Clone)]
pub struct Adapter {
    /// `None` if it takes no commands.
    pub control: Option<Arc<dyn Control>>,
    /// Whether it was closing when it last moved, and a cover has not been
    /// closed since. A toggle moves it the other way then.
    pub was_closing: bool,
    /// Whether its adapter can reach it. This is not read in its state, which
    /// can be any word that a device reports or a person writes.
    pub is_available: bool,
}

impl Home {
    /// Add `entity`, and have the way to report what its device says.
    ///
    /// Its entity id, `light.reading_lamp` say, is the same for this platform,
    /// domain and unique id from now on, and after every restart.
    ///
    /// Its state is `unknown` until the first [`report`](OwnEntity::report).
    /// What it can do ([`feature`](crate::feature)) is known if it has said that
    /// before, also before the last start. Of one that is new nobody knows it:
    /// an adapter that does reports `unknown` together with it at once, so that
    /// the device can be asked for that before it has said how it is.
    ///
    /// If its device cannot be reached at the moment, this is for
    /// [`add_unavailable`](Self::add_unavailable).
    ///
    /// `control` is the way to its device; without one, for a sensor say, no
    /// service can ask it for anything.
    ///
    /// Adding it again brings what has changed about it, a new name or
    /// `control`, and leaves its state as it is.
    ///
    /// # Errors
    /// There is no telling this entity from others, or its device from other
    /// devices, or its domain is none.
    pub fn add(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
    ) -> Result<OwnEntity, Refused> {
        self.add_as(entity, control, true)
    }

    /// As [`add`](Self::add), for a device that cannot be reached at the moment.
    /// It is `unavailable` from the beginning on.
    ///
    /// With [`add`](Self::add) it would be `unknown` first and then go away. If it
    /// was away before the last start as well, nothing has happened to it, and a
    /// rule that says when it goes away would say so at every start.
    ///
    /// # Errors
    /// As for [`add`](Self::add).
    pub fn add_unavailable(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
    ) -> Result<OwnEntity, Refused> {
        let _turn = self.inner.turn()?;
        let own = self.add_as(entity, control, false)?;
        // One that is added again was there until now, perhaps.
        own.set_available(false)?;
        Ok(own)
    }

    fn add_as(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
        is_available: bool,
    ) -> Result<OwnEntity, Refused> {
        let platform = entity.platform.clone();
        let (domain, unique_id) = (entity.domain.clone(), entity.unique_id.clone());
        Ok(OwnEntity {
            id_then: self.add_entity_as(entity, control, is_available)?,
            home: self.clone(),
            platform,
            domain,
            unique_id,
        })
    }

    /// Add something that sets a device up and is not what people have it for:
    /// a switch, say, by which a sensor stops to notice who moves
    /// (`EntityCategory.CONFIG`).
    ///
    /// It is asked when it is named, and with all of its domain. A call for a
    /// room or for a device leaves it out. The rest is as for
    /// [`add`](Self::add).
    ///
    /// # Errors
    /// As for [`add`](Self::add).
    pub fn add_setting(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
    ) -> Result<OwnEntity, Refused> {
        // Nobody finds it through its room in between.
        let _turn = self.inner.turn()?;
        let own = self.add(entity, control)?;
        self.is_a_setting(&own);
        Ok(own)
    }

    /// As [`add_setting`](Self::add_setting), for a device that cannot be reached
    /// at the moment ([`add_unavailable`](Self::add_unavailable)).
    ///
    /// # Errors
    /// As for [`add`](Self::add).
    pub fn add_unavailable_setting(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
    ) -> Result<OwnEntity, Refused> {
        let _turn = self.inner.turn()?;
        let own = self.add_unavailable(entity, control)?;
        self.is_a_setting(&own);
        Ok(own)
    }

    fn is_a_setting(&self, own: &OwnEntity) {
        let known = self.inner.known.write();
        known.set_category(&own.id_then, Some(EntityCategory::Config));
    }

    /// The entities of `platform` that the home knows, in the order of their
    /// entity ids: those that have been added, and those from before the last
    /// start that have not been added again. An adapter removes the ones its
    /// devices do not have any more.
    #[must_use]
    pub fn own_entities(&self, platform: &str) -> Vec<OwnEntity> {
        let known = self.inner.known.read().entities.list();
        let own = known.into_iter().filter(|one| one.platform == platform);
        own.map(|entity| OwnEntity {
            home: self.clone(),
            platform: entity.platform,
            domain: entity.domain,
            unique_id: entity.unique_id,
            id_then: entity.entity_id,
        })
        .collect()
    }

    /// Whether an adapter has taken this entity out of the home
    /// ([`OwnEntity::remove`]), and [`add`](Self::add) is going to put it back as
    /// it was.
    ///
    /// For an adapter that has rooms of its own for its things. It is a new
    /// thing for the adapter and not for the home: where a person has put it, it
    /// stays.
    #[must_use]
    pub fn remembers(&self, platform: &str, domain: &str, unique_id: &str) -> bool {
        let known = self.inner.known.read();
        known.remembers(platform, domain, unique_id)
    }

    /// Add `entity`, and have its entity id.
    ///
    /// An adapter uses [`add`](Self::add) instead. What it says by an entity id
    /// ([`report`](Self::report), [`set_available`](Self::set_available),
    /// [`remove_entity`](Self::remove_entity)) goes to whatever has that id at
    /// the moment, and that can be the lamp of somebody else.
    ///
    /// # Errors
    /// As for [`add`](Self::add).
    pub fn add_entity(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
    ) -> Result<String, Refused> {
        self.add_entity_as(entity, control, true)
    }

    fn add_entity_as(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
        is_available: bool,
    ) -> Result<String, Refused> {
        let home = &*self.inner;
        let _turn = home.turn()?;
        let id = {
            let mut known = home.known.write();
            let id = known.add(entity)?;
            known.set_category(&id, None);
            id
        };
        home.has_changed();
        let before = {
            let mut adapters = home.adapters.lock();
            let before = adapters.get(&id);
            let adapter = Adapter {
                control,
                was_closing: before.is_some_and(|before| before.was_closing),
                is_available: before.map_or(is_available, |before| before.is_available),
            };
            adapters.insert(id.clone(), adapter)
        };
        if before.is_some() {
            home.show_name(&id);
        } else {
            home.write(&id, unreported(is_available), home.abilities(&id));
        }
        home.let_go(before);
        Ok(id)
    }

    /// Write down what the device of `entity_id` has reported. An adapter uses
    /// [`OwnEntity::report`] instead.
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
        if let Some(adapter) = self.inner.adapters.lock().get_mut(entity_id) {
            adapter.is_available = true;
            match state {
                "closing" => adapter.was_closing = true,
                "opening" => adapter.was_closing = false,
                // It can only have been opened since, whoever did it.
                "closed" if entity_id.starts_with("cover.") => adapter.was_closing = false,
                _ => {}
            }
        }
        self.inner.remember(entity_id, &attributes);
        self.inner.write(entity_id, state, attributes);
        Ok(())
    }

    /// Say whether the device of `entity_id` can be reached. An adapter uses
    /// [`OwnEntity::set_available`] instead.
    ///
    /// # Errors
    /// [`Refused::NotAdded`]
    pub fn set_available(&self, entity_id: &str, available: bool) -> Result<(), Refused> {
        let _turn = self.inner.turn()?;
        self.inner.added(entity_id)?;
        if self.inner.is_available(entity_id) != available {
            if let Some(adapter) = self.inner.adapters.lock().get_mut(entity_id) {
                adapter.is_available = available;
            }
            let abilities = self.inner.abilities(entity_id);
            self.inner
                .write(entity_id, unreported(available), abilities);
        }
        Ok(())
    }

    /// Remove an entity for good: its state, its id, its name and its room,
    /// and its device if that has no other. This is for a person who wants it
    /// out of the home, so nothing of it is remembered, and if it is added
    /// again it is a new one. An adapter uses [`OwnEntity::remove`], or
    /// [`OwnEntity::forget`].
    ///
    /// # Errors
    /// [`Refused::NoEntity`]
    pub fn remove_entity(&self, entity_id: &str) -> Result<(), Refused> {
        self.take_out(entity_id, Known::remove)
    }

    /// Have `entity_id` out of the home, and out of what it knows by `remove`.
    fn take_out(
        &self,
        entity_id: &str,
        remove: fn(&mut Known, &str) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        let home = &*self.inner;
        let _turn = home.turn()?;
        remove(&mut home.known.write(), entity_id)?;
        home.has_changed();
        let before = home.adapters.lock().remove(entity_id);
        home.states.async_remove(entity_id, None);
        home.let_go(before);
        Ok(())
    }
}

/// The state of an entity whose device has not reported one yet, or not since it
/// is there again.
const fn unreported(is_available: bool) -> &'static str {
    if is_available {
        STATE_UNKNOWN
    } else {
        STATE_UNAVAILABLE
    }
}

impl Inner {
    /// Drop `owned`, which is code of an adapter. It may wait for a thread of its
    /// own, and that one for a turn to report something, so whoever has the turn
    /// must not do it.
    pub fn let_go<T: Send + 'static>(&self, owned: Option<T>) {
        if let Some(owned) = owned {
            self.tasks.spawn_blocking(move || drop(owned));
        }
    }

    /// Give every entity the home knows from before a state: `unavailable`, as
    /// Home Assistant does (`RegistryEntry.write_unavailable_state`,
    /// `helpers/entity_registry.py`).
    pub fn show_known(&self) {
        let entities = self.known.read().entities.list();
        for entity in entities {
            let mut restored = self.abilities(&entity.entity_id);
            restored.insert(ATTR_RESTORED.to_owned(), Value::Bool(true));
            self.write(&entity.entity_id, STATE_UNAVAILABLE, restored);
        }
    }

    /// What `entity_id` can do, as it has said last.
    fn abilities(&self, entity_id: &str) -> Attributes {
        self.known.read().abilities(entity_id)
    }

    /// Remember what `entity_id` can do from a report of it, in which it has
    /// `said` this.
    fn remember(&self, entity_id: &str, said: &Attributes) {
        let domain = entity_id.split_once('.').map_or("", |(domain, _)| domain);
        let now = abilities::of(domain, said);
        if now != self.abilities(entity_id) {
            self.known.write().set_abilities(entity_id, now);
            self.due_abilities.has_changed();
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
        let adapters = self.adapters.lock();
        adapters.get(entity_id).is_some_and(|one| one.is_available)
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
            tracing::error!(
                target: "cave_home_hub",
                "a state cannot be shown: {error} — start your home again, and update it if that \
                 does not help"
            );
        }
    }
}

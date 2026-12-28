// SPDX-License-Identifier: Apache-2.0
//! What the home has of an access point, and how it becomes what the access
//! point says.

use super::things::{PLATFORM, Spot, Thing, View};
use super::way::{Link, Way};
use super::{LOG, time};
use ::time::OffsetDateTime;
use cave_home_core::AreaRegistry;
use cave_home_free_home::DeviceSerial;
use cave_home_hub::{
    AreaEntry, Attributes, Control, DeviceInfo, Home, NewEntity, OwnEntity, Refused,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// What tells an entity from all others: its domain and its unique id.
type Key = (String, String);

/// The entities of an access point in the home.
pub struct Shown {
    home: Home,
    link: Arc<Link>,
    /// How long something may be missing before it is taken for gone.
    patience: Duration,
    entities: BTreeMap<Key, Entity>,
    /// What the rooms are called.
    rooms: BTreeMap<Spot, String>,
    /// Since when something has been missing.
    missing: HashMap<Key, Instant>,
}

struct Entity {
    own: OwnEntity,
    /// What the home was told when it was added last.
    name: String,
    device: DeviceInfo,
    /// Where its device is, and where it is itself.
    spots: (Option<Spot>, Option<Spot>),
    way: Option<Arc<Way>>,
    is_event: bool,
    /// What was reported last, `None` while it is not available.
    reported: Option<(String, Attributes)>,
    /// When a wall switch was pressed last, and how.
    pressed: Option<(OffsetDateTime, Attributes)>,
}

impl Shown {
    pub fn new(home: Home, link: Arc<Link>, patience: Duration) -> Self {
        Self {
            home,
            link,
            patience,
            entities: BTreeMap::new(),
            rooms: BTreeMap::new(),
            missing: HashMap::new(),
        }
    }

    /// Have the home show `view`, which is everything the access point knows.
    /// Returns whether something is missing in it that may still come back.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn show(&mut self, view: &View) -> Result<bool, Refused> {
        self.rename_rooms(&view.rooms)?;
        for thing in &view.things {
            match self.show_one(thing) {
                Ok(()) => {}
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::warn!(
                        target: LOG,
                        "`{}` is left out: {error} — start your home again, and update it if that \
                         does not help",
                        thing.name
                    );
                }
            }
        }
        self.remove_missing(view)
    }

    /// The unique ids of the door openers that the home knows, also from before
    /// this start.
    pub fn locks(&self) -> HashSet<String> {
        let own = self.home.own_entities(PLATFORM).into_iter();
        let locks = own.filter(|own| own.domain() == "lock");
        locks.map(|own| own.unique_id().to_owned()).collect()
    }

    /// Have the home show how `thing` is, if it knows it.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn refresh(&mut self, thing: &Thing) -> Result<(), Refused> {
        let key = (thing.domain.to_owned(), thing.unique_id.clone());
        self.entities
            .get_mut(&key)
            .map_or(Ok(()), |entity| still(entity.show(thing)))
    }

    /// The adapter ends: nothing of it is available.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn end(&self) -> Result<(), Refused> {
        for entity in self.entities.values() {
            still(entity.own.set_available(false))?;
        }
        Ok(())
    }

    /// The access point cannot be reached: nobody knows how anything is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn nothing_is_known(&mut self) -> Result<(), Refused> {
        // What is missing gets its whole time again.
        self.missing.clear();
        for entity in self.entities.values_mut() {
            still(entity.unavailable())?;
        }
        Ok(())
    }

    /// Somebody has pressed `thing`: an event of the type `event_type`.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn press(&mut self, thing: &Thing, event_type: &str) -> Result<(), Refused> {
        let key = (thing.domain.to_owned(), thing.unique_id.clone());
        let Some(entity) = self.entities.get_mut(&key) else {
            return Ok(());
        };
        let details = Attributes::from([("event_type".to_owned(), json!(event_type))]);
        let last = entity.pressed.as_ref().map(|(time, _)| *time);
        entity.pressed = Some((time::after(last), details));
        still(entity.show(thing))
    }

    /// Have the home show which buttons were pressed.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn presses(&mut self) -> Result<(), Refused> {
        for entity in self.entities.values_mut() {
            still(entity.show_press())?;
        }
        Ok(())
    }

    /// Remove the device `serial` for good: the access point has said that it
    /// is gone.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn remove(&mut self, serial: &DeviceSerial) -> Result<(), Refused> {
        for own in self.home.own_entities(PLATFORM) {
            if own.unique_id().split('_').next() == Some(serial.as_str()) {
                self.forget(&own)?;
            }
        }
        Ok(())
    }

    fn forget(&mut self, own: &OwnEntity) -> Result<(), Refused> {
        let key = key(own);
        self.entities.remove(&key);
        self.missing.remove(&key);
        still(own.remove())
    }

    /// Have the rooms of the home follow those that are called something else
    /// now. The things in a room whose new name is taken go there.
    fn rename_rooms(&mut self, rooms: &BTreeMap<Spot, String>) -> Result<(), Refused> {
        let before = std::mem::replace(&mut self.rooms, rooms.clone());
        for (spot, name) in rooms {
            let Some(before) = before.get(spot).filter(|before| *before != name) else {
                continue;
            };
            // A person may have called the room something else long ago. Then
            // it stays as it is.
            let Some(area) = self.area(before) else {
                continue;
            };
            let is_taken = self.area(name).is_some_and(|other| other.id != area.id);
            let renamed = if is_taken {
                Err(Refused::RoomExists(name.clone()))
            } else {
                self.home.areas().rename(&area.id, name)
            };
            match renamed {
                Ok(_) => {}
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(_) => {
                    for entity in self.entities.values_mut() {
                        let (device, own) = &mut entity.spots;
                        if [&*device, &*own].contains(&&Some(spot.clone())) {
                            // As if it had been nowhere, so it is placed anew.
                            (*device, *own) = (None, None);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The room with the name `name`, as the registry tells names apart.
    fn area(&self, name: &str) -> Option<AreaEntry> {
        self.home.areas().list().into_iter().find(|area| {
            let one = AreaRegistry::new();
            one.create(area.name.as_str()).is_ok() && one.get_by_name(name).is_some()
        })
    }

    fn show_one(&mut self, thing: &Thing) -> Result<(), Refused> {
        let key = (thing.domain.to_owned(), thing.unique_id.clone());
        self.missing.remove(&key);
        let is_as_before = self.entities.get(&key).is_some_and(|entity| {
            let target = entity.way.as_ref().map(|way| &way.target);
            entity.name == thing.name
                && entity.device == thing.device
                && target == thing.target.as_ref()
        });
        let known = self.entities.get(&key);
        let is_known = known.is_some();
        // A person has removed it from the home, so it stays away.
        if known.is_some_and(|entity| entity.own.id().is_none()) {
            return Ok(());
        }
        if !is_as_before {
            self.add(&key, thing)?;
        }
        let spots = (thing.device_spot.clone(), thing.spot.clone());
        let Some(entity) = self.entities.get_mut(&key) else {
            return Ok(());
        };
        let (device, own) = std::mem::replace(&mut entity.spots, spots);
        let own_entity = entity.own.clone();
        still(entity.show(thing))?;
        // The home has put a new device into its room itself.
        let device_has_moved = is_known && device != thing.device_spot;
        if device_has_moved || own != thing.spot {
            self.place(&own_entity, thing, device_has_moved, own != thing.spot)?;
        }
        Ok(())
    }

    /// Add `thing` to the home, or tell the home what is new about it.
    fn add(&mut self, key: &Key, thing: &Thing) -> Result<(), Refused> {
        let before = self.entities.remove(key);
        let known = self.home.own_entities(PLATFORM);
        let is_back = self.home.remembers(PLATFORM, &key.0, &key.1);
        let is_new = !is_back && !known.iter().any(|own| self::key(own) == *key);
        let target = thing.target.clone();
        let way = target.map(|target| Arc::new(Way::new(self.link.clone(), target)));
        let spots = before.as_ref().map(|entity| entity.spots.clone());
        // Where it was when this program started, or when it went away, stays as
        // it is: a person may have moved it in the home. From then on it follows
        // the app.
        let spots = spots.unwrap_or_else(|| {
            if is_new {
                (None, None)
            } else {
                (thing.device_spot.clone(), thing.spot.clone())
            }
        });
        let room = thing.device_spot.as_ref();
        let new = NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: thing.unique_id.clone(),
            domain: thing.domain.to_owned(),
            name: thing.name.clone(),
            device: Some(DeviceInfo {
                suggested_area: room.and_then(|spot| self.rooms.get(spot)).cloned(),
                ..thing.device.clone()
            }),
        };
        let control = way.clone().map(|way| way as Arc<dyn Control>);
        let own = self.home.add(new, control)?;
        let (reported, pressed) = before
            .map(|entity| (entity.reported, entity.pressed))
            .unwrap_or_default();
        let entity = Entity {
            own,
            name: thing.name.clone(),
            device: thing.device.clone(),
            spots,
            way,
            is_event: thing.domain == "event",
            reported,
            pressed,
        };
        self.entities.insert(key.clone(), entity);
        Ok(())
    }

    /// Have the device of `own` in the room it is in if it has moved, and
    /// the entity in one of its own if that is another one: a unit in the
    /// cellar switches lamps all over the house. One that has not moved itself
    /// stays where it is, also if a person has put it there.
    fn place(
        &self,
        own: &OwnEntity,
        thing: &Thing,
        device_has_moved: bool,
        has_moved: bool,
    ) -> Result<(), Refused> {
        let entity = own.id().and_then(|id| self.home.entities().get(&id));
        let Some(entity) = entity else {
            return Ok(());
        };
        let (id, device) = (entity.entity_id, entity.device_id.unwrap_or_default());
        if device_has_moved {
            let room = self.room(thing.device_spot.as_ref())?;
            self.home.devices().set_area(&device, room.as_deref())?;
        }
        if has_moved || entity.area_id.is_none() {
            let device = self.home.devices().get(&device);
            let around = device.and_then(|device| device.area_id);
            let room = self.room(thing.spot.as_ref())?;
            let own = room.filter(|room| around.as_ref() != Some(room));
            self.home.entities().set_area(&id, own.as_deref())?;
        }
        Ok(())
    }

    /// The id of the room for `spot`, which is made if it is not there.
    fn room(&self, spot: Option<&Spot>) -> Result<Option<String>, Refused> {
        let Some(name) = spot.and_then(|spot| self.rooms.get(spot)) else {
            return Ok(None);
        };
        if let Some(area) = self.area(name) {
            return Ok(Some(area.id));
        }
        match self.home.areas().create(name) {
            Ok(area) => Ok(Some(area.id)),
            Err(Refused::Stopped) => Err(Refused::Stopped),
            // A name without a letter and a digit is no room.
            Err(_) => Ok(None),
        }
    }

    /// Remove what the access point does not know any more, also what the home
    /// knows from before this start. Returns whether something is missing that
    /// is not removed yet.
    ///
    /// What is not there when somebody looks may come back: an access point
    /// that has just started may not know everything yet. A thing that is
    /// removed is not on the page any more, and comes back with the name and the
    /// room that a person has given it. If nothing is there of what the home
    /// knows, it is another house, and nothing is removed.
    fn remove_missing(&mut self, view: &View) -> Result<bool, Refused> {
        let there: HashSet<(&str, &str)> = view
            .things
            .iter()
            .map(|thing| (thing.domain, thing.unique_id.as_str()))
            .collect();
        let (known, missing): (Vec<_>, Vec<_>) = self
            .home
            .own_entities(PLATFORM)
            .into_iter()
            .partition(|own| there.contains(&(own.domain(), own.unique_id())));
        let mut is_missing = false;
        for own in missing {
            let key = key(&own);
            let since = *self.missing.entry(key.clone()).or_insert_with(Instant::now);
            if !known.is_empty() && since.elapsed() >= self.patience {
                self.forget(&own)?;
                continue;
            }
            is_missing |= !known.is_empty();
            if let Some(entity) = self.entities.get_mut(&key) {
                still(entity.unavailable())?;
            }
        }
        Ok(is_missing)
    }
}

fn key(own: &OwnEntity) -> Key {
    (own.domain().to_owned(), own.unique_id().to_owned())
}

/// A person has removed it from the home: that is no trouble for the others.
fn still(result: Result<(), Refused>) -> Result<(), Refused> {
    match result {
        Err(Refused::Removed(_) | Refused::NoEntity(_)) => Ok(()),
        other => other,
    }
}

impl Entity {
    /// Have the home show how `thing` is, which is this entity.
    fn show(&mut self, thing: &Thing) -> Result<(), Refused> {
        if !thing.is_available && !self.is_event {
            return self.unavailable();
        }
        if let (Some(way), Some(state)) = (&self.way, &thing.state) {
            way.is_shown(state);
        }
        let mut attributes = thing.attributes.clone();
        let state = match &thing.state {
            Some(state) => state.clone(),
            // A button has said nothing yet, or what the home knows is right.
            None if thing.domain == "button" => {
                if self.reported.is_none() {
                    self.own.set_available(true)?;
                    self.reported = Some(Default::default());
                }
                return Ok(());
            }
            None => {
                attributes.insert("event_type".to_owned(), Value::Null);
                let (time, details) = self.pressed.clone().unzip();
                attributes.extend(details.unwrap_or_default());
                time.map_or_else(|| "unknown".to_owned(), time::written)
            }
        };
        let new = (state, attributes);
        if self.reported.as_ref() != Some(&new) {
            self.own.report(&new.0, new.1.clone())?;
            self.reported = Some(new);
        }
        Ok(())
    }

    /// The state of a button is when it was pressed last.
    fn show_press(&self) -> Result<(), Refused> {
        let press = self.way.as_ref().and_then(|way| way.take_press());
        press.map_or(Ok(()), |time| self.own.report(&time, Attributes::new()))
    }

    /// When a wall switch was pressed last stays true, and to come back with
    /// that would look like a press to an automation.
    fn unavailable(&mut self) -> Result<(), Refused> {
        if self.is_event {
            return Ok(());
        }
        self.reported = None;
        self.own.set_available(false)
    }
}

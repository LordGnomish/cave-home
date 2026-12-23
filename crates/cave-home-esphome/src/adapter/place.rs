// SPDX-License-Identifier: Apache-2.0
//! The things of one device in the home: which there are, and how they are.

use super::entities::{Thing, ThingKey, describe};
use super::line::{Directory, Line, Refusal, Way};
use super::mac::MacAddress;
use super::session::Introduction;
use super::wish::Wish;
use super::{PLATFORM, TARGET};
use crate::messages::State;
use cave_home_hub::{Attributes, Home, Refused};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Something that a device does, in the home.
struct Shown {
    thing: Thing,
    entity_id: String,
}

/// The things of one device.
pub struct Place {
    home: Home,
    directory: Arc<Directory>,
    line: Arc<Line>,
    /// By what the device calls them in its messages.
    things: HashMap<ThingKey, Shown>,
    /// Whether the log says that two things cannot be told apart, or that some
    /// are not shown.
    is_said_alike: bool,
    is_said_unknown: bool,
}

impl Place {
    pub fn new(home: Home, directory: Arc<Directory>, line: Arc<Line>) -> Self {
        Self {
            home,
            directory,
            line,
            things: HashMap::new(),
            is_said_alike: false,
            is_said_unknown: false,
        }
    }

    /// The device `mac` at `host` has introduced itself. The home has exactly
    /// what it does from now on: what it does not do any more is removed.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn settle(
        &mut self,
        host: &str,
        mac: MacAddress,
        introduction: Introduction,
    ) -> Result<(), Refused> {
        let mut before = std::mem::take(&mut self.things);
        let version = introduction.version;
        let mut unique = BTreeSet::new();
        let mut found = Vec::new();
        for listed in introduction.things {
            if listed.is_disabled_by_default() {
                continue;
            }
            let entity = describe(&listed, &introduction.info, mac);
            if unique.insert((entity.domain.clone(), entity.unique_id.clone())) {
                found.push((entity, Thing::new(listed, version)));
            } else {
                self.note_alike(host);
            }
        }
        self.remove_all_but(mac, &unique, &mut before)?;

        for (entity, mut thing) in found {
            let key = thing.key();
            let way = Way {
                key,
                line: self.line.clone(),
            };
            let control = thing
                .is_switched_by_the_home()
                .then(|| Arc::new(way.clone()) as _);
            let entity_id = self.home.add_entity(entity, control)?;
            self.directory.insert(entity_id.clone(), way);
            if let Some(before) = before.remove(&key) {
                thing.goes_on_from(before.thing);
            }
            self.things.insert(key, Shown { thing, entity_id });
        }
        if introduction.unknown > 0 {
            self.note_unknown(host, introduction.unknown);
        }
        for shown in self.things.values() {
            self.show(shown)?;
        }
        Ok(())
    }

    /// Remove what the home knows of the device `mac` and is not in `unique`.
    fn remove_all_but(
        &self,
        mac: MacAddress,
        unique: &BTreeSet<(String, String)>,
        before: &mut HashMap<ThingKey, Shown>,
    ) -> Result<(), Refused> {
        let prefix = format!("{mac}-");
        for entity in self.home.entities().list() {
            let is_ours = entity.platform == PLATFORM && entity.unique_id.starts_with(&prefix);
            let key = (entity.domain, entity.unique_id);
            if is_ours && !unique.contains(&key) {
                match self.home.remove_entity(&entity.entity_id) {
                    Err(Refused::Stopped) => return Err(Refused::Stopped),
                    _ => self.directory.remove(&entity.entity_id),
                }
                before.retain(|_, shown| shown.entity_id != entity.entity_id);
            }
        }
        Ok(())
    }

    /// The device has said how something is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hear(&mut self, state: State) -> Result<(), Refused> {
        let key = ThingKey::of(&state);
        let Some(shown) = self.things.get_mut(&key) else {
            return Ok(());
        };
        shown.thing.hears(state);
        self.show_one(key)
    }

    fn show_one(&self, key: ThingKey) -> Result<(), Refused> {
        self.things
            .get(&key)
            .map_or(Ok(()), |shown| self.show(shown))
    }

    fn show(&self, shown: &Shown) -> Result<(), Refused> {
        let (state, attributes) = shown.thing.shown();
        self.report(&shown.entity_id, &state, attributes)
    }

    fn report(&self, id: &str, state: &str, attributes: Attributes) -> Result<(), Refused> {
        match self.home.report(id, state, attributes) {
            Err(Refused::Stopped) => Err(Refused::Stopped),
            // A person has removed it. It is back when the device is.
            _ => Ok(()),
        }
    }

    /// The message for the device when the home wants `wish` of `key`.
    pub fn message(&self, key: ThingKey, wish: &Wish) -> Result<(u32, Vec<u8>), Refusal> {
        let shown = self.things.get(&key).ok_or(Refusal::NotSupported)?;
        shown.thing.message(wish)
    }

    /// The device has been told `wish`. Only a button changes with that: it
    /// has no state of its own but when it was pressed last.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn told(&mut self, key: ThingKey, wish: &Wish) -> Result<(), Refused> {
        if *wish != Wish::Press {
            return Ok(());
        }
        if let Some(shown) = self.things.get_mut(&key) {
            shown.thing.is_pressed();
        }
        self.show_one(key)
    }

    /// The device is not there. What says whether it is there says so, and
    /// nothing is known about the rest until the device is back.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn goes(&mut self) -> Result<(), Refused> {
        for shown in self.things.values_mut() {
            shown.thing.state = None;
            if let Some((state, attributes)) = shown.thing.shown_without_the_device() {
                let _ = self.home.report(&shown.entity_id, &state, attributes);
            } else if self.home.set_available(&shown.entity_id, false) == Err(Refused::Stopped) {
                return Err(Refused::Stopped);
            }
        }
        Ok(())
    }

    /// Nobody speaks for the device any more.
    pub fn leave(&self) {
        for shown in self.things.values() {
            self.directory.remove(&shown.entity_id);
            // The home may have stopped before.
            let _ = self.home.set_available(&shown.entity_id, false);
        }
    }

    fn note_alike(&mut self, host: &str) {
        if !std::mem::replace(&mut self.is_said_alike, true) {
            tracing::warn!(
                target: TARGET,
                "two things of the device at `{host}` have names your home cannot tell apart, so \
                 it shows only one of them; give them names that differ in a letter from a to z or \
                 a digit"
            );
        }
    }

    fn note_unknown(&mut self, host: &str, unknown: usize) {
        if !std::mem::replace(&mut self.is_said_unknown, true) {
            tracing::info!(
                target: TARGET,
                "the device at `{host}` can do {unknown} more things that your home cannot show yet"
            );
        }
    }
}

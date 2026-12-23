// SPDX-License-Identifier: Apache-2.0
//! What the home has of a console.

use cave_home_hub::{Attributes, Control, DeviceInfo, Home, NewEntity, Refused};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::format_description;

/// One thing of the home, as the console has it.
pub struct Thing {
    pub domain: &'static str,
    /// What tells it from all others of its platform and domain, for ever.
    pub unique_id: String,
    pub name: String,
    pub device: Option<DeviceInfo>,
}

/// The things of one platform in the home.
pub struct Shown {
    pub home: Home,
    platform: &'static str,
    /// By domain and unique id.
    entities: BTreeMap<(&'static str, String), Entity>,
}

struct Entity {
    id: String,
    /// What the home was told when it was added last.
    name: String,
    device: Option<DeviceInfo>,
    /// What was reported last, `None` while it is not available.
    reported: Option<(String, Attributes)>,
    /// The last thing that has happened since it has been available, for an
    /// `event`: when, and what.
    happened: Option<(String, Attributes)>,
}

impl Shown {
    pub const fn new(home: Home, platform: &'static str) -> Self {
        Self {
            home,
            platform,
            entities: BTreeMap::new(),
        }
    }

    /// The unique ids of `domain` that the home knows of this platform, also
    /// from before this start.
    pub fn known(&self, domain: &str) -> Vec<String> {
        let entities = self.home.entities().list().into_iter();
        entities
            .filter(|entity| entity.platform == self.platform && entity.domain == domain)
            .map(|entity| entity.unique_id)
            .collect()
    }

    /// Have the home know `thing`. Returns its entity id, `None` if the home
    /// does not take it.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn add(
        &mut self,
        thing: Thing,
        control: impl FnOnce() -> Option<Arc<dyn Control>>,
    ) -> Result<Option<String>, Refused> {
        let key = (thing.domain, thing.unique_id);
        let before = self.entities.get(&key);
        if let Some(entity) = before
            .filter(|entity| entity.name == thing.name && entity.device == thing.device)
            // Somebody may have removed it from the home.
            .filter(|entity| self.home.entities().get(&entity.id).is_some())
        {
            return Ok(Some(entity.id.clone()));
        }
        let new = NewEntity {
            platform: self.platform.to_owned(),
            unique_id: key.1.clone(),
            domain: thing.domain.to_owned(),
            name: thing.name.clone(),
            device: thing.device.clone(),
        };
        let id = match self.home.add_entity(new, control()) {
            Ok(id) => id,
            Err(Refused::Stopped) => return Err(Refused::Stopped),
            Err(error) => {
                tracing::error!(target: "cave_home_unifi", "`{}` is left out: {error}", thing.name);
                return Ok(None);
            }
        };
        let before = self.entities.remove(&key).filter(|entity| entity.id == id);
        let (reported, happened) = before
            .map(|entity| (entity.reported, entity.happened))
            .unwrap_or_default();
        let entity = Entity {
            id: id.clone(),
            name: thing.name,
            device: thing.device,
            reported,
            happened,
        };
        self.entities.insert(key, entity);
        Ok(Some(id))
    }

    /// Report how a thing is, if that is something new.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn report(
        &mut self,
        domain: &'static str,
        unique_id: &str,
        state: &str,
        attributes: Attributes,
    ) -> Result<(), Refused> {
        let key = (domain, unique_id.to_owned());
        let Some(entity) = self.entities.get_mut(&key) else {
            return Ok(());
        };
        let new = (state.to_owned(), attributes);
        if entity.reported.as_ref() == Some(&new) {
            return Ok(());
        }
        let told = self.home.report(&entity.id, state, new.1.clone());
        entity.reported = Some(new);
        self.unless_removed(&key, told)
    }

    /// An `event` is there: it has the time and the kind of what has happened
    /// last, as in Home Assistant (`EventEntity`, `components/event`).
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn listen(&mut self, unique_id: &str, mut attributes: Attributes) -> Result<(), Refused> {
        let entity = self.entities.get(&("event", unique_id.to_owned()));
        let happened = entity.and_then(|entity| entity.happened.clone());
        attributes.insert("event_type".to_owned(), Value::Null);
        let (state, details) =
            happened.unwrap_or_else(|| ("unknown".to_owned(), Attributes::new()));
        attributes.extend(details);
        self.report("event", unique_id, &state, attributes)
    }

    /// Something has happened now: `kind`, with more about it in `details`.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn happens(
        &mut self,
        unique_id: &str,
        kind: &str,
        mut details: Attributes,
        attributes: Attributes,
    ) -> Result<(), Refused> {
        details.insert("event_type".to_owned(), json!(kind));
        let key = ("event", unique_id.to_owned());
        if let Some(entity) = self.entities.get_mut(&key) {
            entity.happened = Some((now(), details));
        }
        self.listen(unique_id, attributes)
    }

    /// Whether the home has been told how this thing is.
    pub fn is_available(&self, domain: &'static str, unique_id: &str) -> bool {
        let entity = self.entities.get(&(domain, unique_id.to_owned()));
        entity.is_some_and(|entity| entity.reported.is_some())
    }

    /// Nobody knows how a thing is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide(&mut self, domain: &'static str, unique_id: &str) -> Result<(), Refused> {
        let key = (domain, unique_id.to_owned());
        let Some(entity) = self.entities.get_mut(&key) else {
            return Ok(());
        };
        entity.reported = None;
        // It does not come back with something that has happened before: a rule
        // would take that for something new, and has no way to tell.
        entity.happened = None;
        let told = self.home.set_available(&entity.id, false);
        self.unless_removed(&key, told)
    }

    /// Nobody knows how anything is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide_all(&mut self) -> Result<(), Refused> {
        let keys: Vec<_> = self.entities.keys().cloned().collect();
        for (domain, unique_id) in keys {
            self.hide(domain, &unique_id)?;
        }
        Ok(())
    }

    /// The console has said that a thing is gone for good.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn remove(&mut self, domain: &'static str, unique_id: &str) -> Result<(), Refused> {
        let removed = self.entities.remove(&(domain, unique_id.to_owned()));
        match removed.map(|entity| self.home.remove_entity(&entity.id)) {
            Some(Err(Refused::Stopped)) => Err(Refused::Stopped),
            _ => Ok(()),
        }
    }

    /// The entity ids of this platform that are there now.
    pub fn id(&self, domain: &'static str, unique_id: &str) -> Option<&str> {
        let entity = self.entities.get(&(domain, unique_id.to_owned()))?;
        Some(&entity.id)
    }

    /// An error only if the home has stopped. If it does not know the entity
    /// any more, somebody has removed it. It is added again when the console
    /// is looked at next.
    fn unless_removed(
        &mut self,
        key: &(&'static str, String),
        told: Result<(), Refused>,
    ) -> Result<(), Refused> {
        match told {
            Err(Refused::Stopped) => Err(Refused::Stopped),
            Err(_) => {
                self.entities.remove(key);
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }
}

/// The fields of the JSON object `value`.
pub fn attributes(value: Value) -> Attributes {
    match value {
        Value::Object(fields) => fields.into_iter().collect(),
        _ => Attributes::new(),
    }
}

/// The time, as Home Assistant writes it in the state of an event.
fn now() -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    OffsetDateTime::now_utc().format(form).unwrap_or_default()
}

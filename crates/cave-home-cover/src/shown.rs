// SPDX-License-Identifier: Apache-2.0
//! What the home shows of the devices of one adapter.

use cave_home_core::DeviceInfo;
use cave_home_hub::{Attributes, Control, Home, NewEntity, OwnEntity, Refused};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::format_description;

/// The state of something that nobody knows anything about.
pub const UNKNOWN: &str = "unknown";

/// One thing a device does or tells, as it is at the moment.
pub struct Thing {
    pub domain: &'static str,
    pub unique_id: String,
    pub name: String,
    pub device: DeviceInfo,
    /// `None` if there is no way to know at the moment.
    pub state: Option<String>,
    pub attributes: Attributes,
    pub control: Option<Arc<dyn Control>>,
}

/// The attributes in `value`, without those that are `null`.
pub fn attributes(value: Value) -> Attributes {
    let Value::Object(fields) = value else {
        return Attributes::new();
    };
    fields
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .collect()
}

/// This moment, as Home Assistant writes when a button was pressed.
pub fn now() -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    OffsetDateTime::now_utc().format(form).unwrap_or_default()
}

type Key = (&'static str, String);

struct Entity {
    own: OwnEntity,
    added: NewEntity,
    /// What the home has heard last, `None` if it is not available.
    reported: Option<(String, Attributes)>,
}

impl Entity {
    fn report(&mut self, state: String, attributes: Attributes) -> Result<(), Refused> {
        let said = (state, attributes);
        if self.reported.as_ref() != Some(&said) {
            unless_stopped(self.own.report(&said.0, said.1.clone()))?;
            self.reported = Some(said);
        }
        Ok(())
    }

    fn hide(&mut self) -> Result<(), Refused> {
        self.reported = None;
        unless_stopped(self.own.set_available(false))
    }
}

/// Only that the home has stopped ends anything. Somebody may have taken one
/// thing out of the home, and the others go on.
fn unless_stopped(result: Result<(), Refused>) -> Result<(), Refused> {
    result.or_else(|refused| match refused {
        Refused::Stopped => Err(refused),
        _ => Ok(()),
    })
}

/// The entities of one adapter in the home.
pub struct Shown {
    home: Home,
    platform: &'static str,
    entities: BTreeMap<Key, Entity>,
}

impl Shown {
    pub const fn new(home: Home, platform: &'static str) -> Self {
        Self {
            home,
            platform,
            entities: BTreeMap::new(),
        }
    }

    /// Have the home show `things`. Those it has shown before and that are not
    /// among them are not available any more.
    ///
    /// # Errors
    /// [`Refused::Stopped`], here and everywhere below.
    pub fn show(&mut self, things: Vec<Thing>) -> Result<(), Refused> {
        let mut before = std::mem::take(&mut self.entities);
        for thing in things {
            let key = (thing.domain, thing.unique_id.clone());
            if let Some(entity) = self.one(thing, before.remove(&key))? {
                self.entities.insert(key, entity);
            }
        }
        for (key, mut entity) in before {
            entity.hide()?;
            self.entities.insert(key, entity);
        }
        Ok(())
    }

    fn one(&self, thing: Thing, before: Option<Entity>) -> Result<Option<Entity>, Refused> {
        let added = NewEntity {
            platform: self.platform.to_owned(),
            unique_id: thing.unique_id,
            domain: thing.domain.to_owned(),
            name: thing.name,
            device: Some(thing.device),
        };
        let mut entity = match before {
            Some(entity) if entity.added == added => entity,
            before => match self.add(added.clone(), thing.control, thing.state.is_some()) {
                Ok(own) => Entity {
                    own,
                    added,
                    reported: before.and_then(|entity| entity.reported),
                },
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::warn!(
                        target: crate::LOG,
                        "`{}` is left out: {error} — start your home again, and update it if that \
                         does not help",
                        added.name
                    );
                    return Ok(None);
                }
            },
        };
        match thing.state {
            Some(state) => entity.report(state, thing.attributes)?,
            None => entity.hide()?,
        }
        Ok(Some(entity))
    }

    /// One that is away has not been there a moment before.
    fn add(
        &self,
        entity: NewEntity,
        control: Option<Arc<dyn Control>>,
        is_there: bool,
    ) -> Result<OwnEntity, Refused> {
        if is_there {
            self.home.add(entity, control)
        } else {
            self.home.add_unavailable(entity, control)
        }
    }

    /// Nobody knows how anything is.
    pub fn hide(&mut self) -> Result<(), Refused> {
        self.entities.values_mut().try_for_each(Entity::hide)
    }

    /// Take everything out of the home that `is_gone` says so for, by its
    /// unique id: its device has left the house.
    pub fn remove(&mut self, is_gone: impl Fn(&str) -> bool) -> Result<(), Refused> {
        self.entities.retain(|(_, id), _| !is_gone(id));
        for own in self.home.own_entities(self.platform) {
            if is_gone(own.unique_id()) {
                unless_stopped(own.remove())?;
            }
        }
        Ok(())
    }
}

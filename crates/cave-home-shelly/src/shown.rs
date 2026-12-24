// SPDX-License-Identifier: Apache-2.0
//! What the home has of one device, and how it becomes what the device says.

use crate::orders::{Orders, Way};
use crate::thing::{PLATFORM, Reading, Target, Thing};
use crate::words::Language;
use cave_home_hub::{
    Attributes, Context, Control, Event, EventOrigin, Home, NewEntity, OwnEntity, Refused,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::format_description;

/// The event of the home for a button, as in Home Assistant
/// (`EVENT_SHELLY_CLICK`, `components/shelly/const.py`).
const CLICK: &str = "shelly.click";

/// What tells an entity from all others: its domain and its unique id.
type Key = (&'static str, String);

/// The entities of one device in the home.
pub struct Shown {
    home: Home,
    pub language: Language,
    orders: Arc<Orders>,
    entities: BTreeMap<Key, Entity>,
}

struct Entity {
    /// The way to tell the home about it, and about nothing else that may have
    /// its entity id one day.
    own: OwnEntity,
    /// What the home was told when it was added last.
    added: NewEntity,
    target: Option<Target>,
    /// What was reported last, `None` while it is not available.
    reported: Option<(String, Attributes)>,
    /// When a button was pressed last, and how.
    pressed: Option<(String, &'static str)>,
}

/// A button that was pressed.
pub struct Press {
    /// The unique id of its entity.
    pub unique_id: String,
    pub kind: &'static str,
    /// The number of the button, from 1 on.
    pub channel: u64,
    /// What the device calls itself.
    pub device: String,
    pub generation: u64,
}

/// The first number of what a household makes or pairs. The device gives a
/// number again as soon as it is free.
const LENT: u64 = 200;

/// Whether something else can get the unique id that ends with `part` one day:
/// `boolean:200-boolean_generic`, but not `switch:0`.
fn has_lent_number(part: &str) -> bool {
    let component = part.split('-').next().unwrap_or_default();
    let number = component.split_once(':').map(|(_, number)| number);
    let number = number.and_then(|number| number.parse::<u64>().ok());
    number.is_some_and(|number| number >= LENT)
}

impl Shown {
    pub const fn new(home: Home, language: Language, orders: Arc<Orders>) -> Self {
        Self {
            home,
            language,
            orders,
            entities: BTreeMap::new(),
        }
    }

    /// Have the home show `things` and nothing else of this device.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn show(&mut self, things: Vec<Thing>) -> Result<(), Refused> {
        let mut before = std::mem::take(&mut self.entities);
        for thing in things {
            let key = (thing.domain, thing.unique_id.clone());
            let name = thing.name.clone();
            match self.one(thing, before.remove(&key)) {
                Ok(entity) => {
                    self.entities.insert(key, entity);
                }
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => tracing::warn!(target: crate::LOG, "`{name}` is left out: {error}"),
            }
        }
        for (key, mut entity) in before {
            entity.hide()?;
            self.entities.insert(key, entity);
        }
        Ok(())
    }

    fn one(&self, thing: Thing, before: Option<Entity>) -> Result<Entity, Refused> {
        let new = NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: thing.unique_id,
            domain: thing.domain.to_owned(),
            name: thing.name,
            device: Some(thing.device),
        };
        let mut entity = match before {
            Some(before) if before.added == new && before.target == thing.target => before,
            before => {
                let way = thing.target.clone().map(|target| {
                    let orders = self.orders.clone();
                    Arc::new(Way { target, orders })
                });
                let control = way.map(|way| way as Arc<dyn Control>);
                // The home has forgotten how it was if somebody has removed it.
                let is_there = before
                    .as_ref()
                    .is_some_and(|before| before.own.id().is_some());
                let own = self.home.add(new.clone(), control)?;
                let (reported, pressed) = before
                    .map(|before| (before.reported.filter(|_| is_there), before.pressed))
                    .unwrap_or_default();
                Entity {
                    own,
                    added: new,
                    target: thing.target,
                    reported,
                    pressed,
                }
            }
        };
        let mut attributes = thing.attributes;
        match thing.reading {
            Reading::Away => entity.hide()?,
            Reading::Is(state) => entity.report(state, attributes)?,
            Reading::Pressed => {
                let (time, kind) = entity.pressed.clone().unzip();
                attributes.insert("event_type".to_owned(), json!(kind));
                let state = time.unwrap_or_else(|| crate::thing::UNKNOWN.to_owned());
                entity.report(state, attributes)?;
            }
        }
        Ok(entity)
    }

    /// Remove what the home has of the device `mac` from before and what is not
    /// there any more, if `is_gone` says so for its domain and its unique id.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn forget(
        &mut self,
        mac: &str,
        is_gone: impl Fn(&str, &str) -> bool,
    ) -> Result<(), Refused> {
        let there = |domain: &str, unique_id: &str| {
            let mut entities = self.entities.iter();
            entities.any(|((one, id), entity)| {
                *one == domain && id == unique_id && entity.reported.is_some()
            })
        };
        let start = format!("{mac}-");
        let mut gone = Vec::new();
        for own in self.home.own_entities(PLATFORM) {
            if own.unique_id().starts_with(&start)
                && !there(own.domain(), own.unique_id())
                && is_gone(own.domain(), own.unique_id())
            {
                gone.push(own);
            }
        }
        for own in gone {
            let part = own.unique_id().get(start.len()..).unwrap_or_default();
            unless_stopped(if has_lent_number(part) {
                own.forget()
            } else {
                own.remove()
            })?;
            self.entities
                .retain(|(domain, id), _| *domain != own.domain() || id != own.unique_id());
        }
        Ok(())
    }

    /// Nobody knows how anything is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide(&mut self) -> Result<(), Refused> {
        let mut entities = self.entities.values_mut();
        entities.try_for_each(Entity::hide)
    }

    /// Hide everything and know nothing of it any more: another device may be
    /// there next time.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn clear(&mut self) -> Result<(), Refused> {
        let hidden = self.hide();
        self.entities.clear();
        hidden
    }

    /// Have the home hear of `press`.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn press(&mut self, press: &Press) -> Result<(), Refused> {
        let key = (crate::thing::EVENT, press.unique_id.clone());
        let Some(entity) = self.entities.get_mut(&key) else {
            return Ok(());
        };
        let id = entity.own.id();
        let known = id.and_then(|id| self.home.entities().get(&id));
        let data = json!({
            "device_id": known.and_then(|entity| entity.device_id),
            "device": press.device,
            "channel": press.channel,
            "click_type": press.kind,
            "generation": press.generation,
        });
        let (origin, context) = (EventOrigin::Local, Context::new());
        let click = Event::new(CLICK.to_owned(), data, origin, context);
        self.home.bus().fire(click);
        let time = now();
        entity.pressed = Some((time.clone(), press.kind));
        if let Some((_, mut attributes)) = entity.reported.clone() {
            attributes.insert("event_type".to_owned(), Value::from(press.kind));
            entity.report(time, attributes)?;
        }
        Ok(())
    }
}

impl Entity {
    fn report(&mut self, state: String, attributes: Attributes) -> Result<(), Refused> {
        let new = Some((state, attributes));
        if self.reported != new {
            if let Some((state, attributes)) = &new {
                unless_stopped(self.own.report(state, attributes.clone()))?;
            }
            self.reported = new;
        }
        Ok(())
    }

    fn hide(&mut self) -> Result<(), Refused> {
        self.reported = None;
        unless_stopped(self.own.set_available(false))
    }
}

/// An error only if the home has stopped. Anything else is about one entity,
/// which somebody has removed: it stays away as long as the device is there,
/// and the others stay as they are.
fn unless_stopped<T>(told: Result<T, Refused>) -> Result<(), Refused> {
    match told {
        Err(Refused::Stopped) => Err(Refused::Stopped),
        Err(refused) => {
            tracing::debug!(target: crate::LOG, "{refused}");
            Ok(())
        }
        Ok(_) => Ok(()),
    }
}

/// The time, as Home Assistant writes it in the state of an event.
fn now() -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    OffsetDateTime::now_utc().format(form).unwrap_or_default()
}

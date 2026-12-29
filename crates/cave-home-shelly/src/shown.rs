// SPDX-License-Identifier: Apache-2.0
//! What the home has of one device, and how it becomes what the device says.

use crate::orders::{Orders, Way};
use crate::thing::{BLUETOOTH, PLATFORM, Reading, Target, Thing};
use crate::words::Language;
use cave_home_hub::{
    Attributes, Context, Control, Event, EventOrigin, Home, NewEntity, OwnEntity, Refused,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    /// Whether the device has it, also if it is not available at the moment.
    is_there: bool,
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

/// The first number of what a household connects, makes or pairs: 100 for a
/// probe at an add-on, and 200 for everything else. The device gives a number
/// again as soon as it is free.
const LENT: u64 = 100;

/// How many entities of guests the home is asked to remember between a start
/// and the next one. It remembers a thousand altogether, and those of all others
/// are among them.
const REMEMBERED: usize = 200;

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
            entity.is_there = false;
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
            Some(before) if before.added == new && before.target == thing.target => Entity {
                is_there: true,
                ..before
            },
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
                    is_there: true,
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
    /// What may get the number of something else is forgotten, or the next one
    /// would have the name, the room and the rules of this one. If it is not
    /// `is_sure` that it is gone, it is remembered as well.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn forget(
        &mut self,
        mac: &str,
        is_sure: bool,
        is_gone: impl Fn(&str, &str) -> bool,
    ) -> Result<(), Refused> {
        let there = |own: &OwnEntity| {
            let mut entities = self.entities.iter();
            entities.any(|((domain, id), entity)| {
                *domain == own.domain() && id == own.unique_id() && entity.is_there
            })
        };
        let start = format!("{mac}-");
        let is_lent = |own: &OwnEntity| {
            let part = own.unique_id().strip_prefix(&start);
            is_sure && part.is_some_and(has_lent_number)
        };
        let gone = self.all_of(mac).into_iter();
        let gone = gone.filter(|own| !there(own) && is_gone(own.domain(), own.unique_id()));
        // A device is remembered with the last thing that is.
        let (lent, own): (Vec<_>, Vec<_>) = gone.partition(is_lent);
        for own in &lent {
            unless_stopped(own.forget())?;
        }
        for own in &own {
            unless_stopped(own.remove())?;
        }
        for own in lent.iter().chain(&own) {
            self.entities
                .retain(|(domain, id), _| *domain != own.domain() || id != own.unique_id());
        }
        Ok(())
    }

    /// Everything the home has of the device `mac`, also from before the last
    /// start. The valves it speaks for are known by an address of their own.
    fn all_of(&self, mac: &str) -> Vec<OwnEntity> {
        let mut starts = vec![format!("{mac}-")];
        let devices = self.home.devices().list();
        let identity = (PLATFORM.to_owned(), mac.to_owned());
        let whole = devices
            .iter()
            .find(|device| device.identifiers.contains(&identity));
        for device in &devices {
            if whole.is_some() && device.via_device_id.as_ref() == whole.map(|whole| &whole.id) {
                let valves = device.connections.iter();
                let valves = valves.filter(|(kind, _)| kind == BLUETOOTH);
                starts.extend(valves.map(|(_, address)| format!("{address}-")));
            }
        }
        let mut own = self.home.own_entities(PLATFORM);
        own.retain(|own| {
            let mut starts = starts.iter();
            starts.any(|start| own.unique_id().starts_with(start))
        });
        own
    }

    /// Take everything of the device `mac` out of the home: it has found the hub
    /// by itself, and does not come any more. When it comes again, it has its
    /// entity ids again. `remembered` is how many entities of guests the home has
    /// been asked to remember.
    ///
    /// If a person has given a name or a room to anything of it, all of it stays
    /// and is not available.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn leave(&mut self, mac: &str, remembered: &AtomicUsize) -> Result<(), Refused> {
        let all = self.all_of(mac);
        if all.iter().any(|own| self.is_named(own)) {
            return self.clear();
        }
        self.entities.clear();
        for own in all {
            let is_remembered = remembered.fetch_add(1, Ordering::Relaxed) < REMEMBERED;
            unless_stopped(if is_remembered {
                own.remove()
            } else {
                own.forget()
            })?;
        }
        Ok(())
    }

    /// Whether a person has given a name or a room to this entity, or to its
    /// device.
    fn is_named(&self, own: &OwnEntity) -> bool {
        let entity = own.id().and_then(|id| self.home.entities().get(&id));
        entity.is_some_and(|entity| {
            let device = entity.device_id;
            let device = device.and_then(|id| self.home.devices().get(&id));
            entity.name.is_some()
                || entity.area_id.is_some()
                || device
                    .is_some_and(|device| device.name_by_user.is_some() || device.area_id.is_some())
        })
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

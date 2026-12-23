// SPDX-License-Identifier: Apache-2.0
//! Everything that has been announced, and what the home knows of it.

use crate::announcement::{self, Announcement, Id, Part, Place, Says};
use crate::control::{Asked, Order, Outlet, Whom};
use crate::entity::{Description, Entity, PLATFORM, View};
use crate::fields::{Fields, Problem};
use crate::kinds::Thing;
use crate::notes::Notes;
use crate::routes::{Number, Routes};
use crate::template::Said;
use crate::wish::{AskError, Wish};
use cave_home_hub::{Control, DeviceInfo, Home, NewEntity, Refused};
use serde_json::{Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use tokio::sync::mpsc;

/// The most things the home shows that have introduced themselves, counted
/// with those it knows from before. Those keep their place whatever else is
/// announced.
pub const MAX_ENTITIES: usize = 4096;
/// The most devices they belong to.
pub const MAX_DEVICES: usize = 512;
/// The most things that belong to one device.
pub const MAX_ENTITIES_OF_A_DEVICE: usize = 256;

/// The most bytes of a message that is looked at.
const MAX_MESSAGE: usize = 1024 * 1024;

/// How often the home is told about one thing: twenty times at once, and then
/// five times a second. The last state is never left out.
const AT_ONCE: u32 = 20;
const EACH: Duration = Duration::from_millis(200);

/// How long after a change in the home it is looked at whose devices they are.
const SOON: Duration = Duration::from_millis(500);

/// The device families that the hub speaks to itself, and that can introduce
/// themselves here as well.
const NATIVE: [&str; 1] = ["tasmota"];

/// Now, by the clock of the runtime and by that on the wall.
pub type Now = (Instant, OffsetDateTime);

/// An announced thing.
struct Held {
    entity: Entity,
    /// The topic it was announced on.
    source: String,
    id: Id,
    /// What was announced, to tell the same from something new.
    hash: u64,
    unique_id: String,
    /// The device it is counted for.
    device: Option<String>,
    /// Its id in the home, `None` if it is not shown.
    entity_id: Option<String>,
    /// How the home shows it, `None` if it has not been told yet.
    told: Option<View>,
    /// When the home would have been told everything if it was told evenly.
    even: Option<Instant>,
    /// When it is looked at again.
    due: Option<Instant>,
}

pub struct Devices {
    home: Home,
    prefix: String,
    orders: mpsc::Sender<Order>,
    next: Number,
    held: HashMap<Number, Held>,
    by_id: HashMap<Id, Number>,
    by_unique_id: HashMap<(String, String), Number>,
    by_entity_id: HashMap<String, Number>,
    by_source: HashMap<String, BTreeSet<Number>>,
    /// How many things each device has.
    counts: HashMap<String, usize>,
    /// What the home knows from before and nobody has announced again yet, by
    /// domain and unique id.
    remembered: HashSet<(String, String)>,
    pub routes: Routes,
    due: BTreeSet<(Instant, Number)>,
    /// The hardware addresses of the devices the hub speaks to itself.
    native: HashSet<String>,
    /// When that is looked at again.
    look_at: Option<Instant>,
    notes: Notes,
}

impl Devices {
    pub fn new(home: Home, prefix: String, orders: mpsc::Sender<Order>) -> Self {
        let known = home.entities().list();
        let ours = known
            .into_iter()
            .filter(|entity| entity.platform == PLATFORM);
        let mut devices = Self {
            remembered: ours
                .map(|entity| (entity.domain, entity.unique_id))
                .collect(),
            home,
            prefix,
            orders,
            next: 0,
            held: HashMap::new(),
            by_id: HashMap::new(),
            by_unique_id: HashMap::new(),
            by_entity_id: HashMap::new(),
            by_source: HashMap::new(),
            counts: HashMap::new(),
            routes: Routes::default(),
            due: BTreeSet::new(),
            native: HashSet::new(),
            look_at: None,
            notes: Notes::default(),
        };
        devices.native = devices.native_addresses();
        devices
    }

    /// Take in a message.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn hear(
        &mut self,
        topic: &str,
        payload: &[u8],
        is_kept: bool,
        now: Now,
    ) -> Result<(), Refused> {
        if let Some(place) = Place::read(&self.prefix, topic) {
            let read = std::str::from_utf8(payload)
                .map_err(|_| Problem::NotReadable)
                .and_then(|payload| announcement::read(place, payload));
            self.announce(topic, read, now)?;
        }
        let listeners = self.routes.listeners(topic, is_kept);
        if listeners.is_empty() || payload.len() > MAX_MESSAGE {
            return Ok(());
        }
        let Ok(text) = std::str::from_utf8(payload) else {
            return Ok(());
        };
        // Read once for all of them.
        let said = Said::new(text, is_kept);
        for (number, filters) in listeners {
            let Some(held) = self.held.get_mut(&number) else {
                continue;
            };
            let entity_id = held.entity_id.as_deref().unwrap_or_default();
            held.entity.hear(topic, &said, entity_id, now, |filter| {
                filters.iter().any(|known| known == filter)
            });
            self.show(number, now.0)?;
        }
        Ok(())
    }

    fn announce(
        &mut self,
        topic: &str,
        announcement: Result<Announcement, Problem>,
        now: Now,
    ) -> Result<(), Refused> {
        let parts = match announcement {
            Ok(Announcement::Parts(parts)) => parts,
            Ok(Announcement::Gone) => {
                self.notes.forget_all(topic);
                for number in self.by_source.remove(topic).unwrap_or_default() {
                    self.remove(number)?;
                }
                return Ok(());
            }
            Ok(Announcement::Moves) => {
                self.notes.forget_all(topic);
                for number in self.by_source.remove(topic).unwrap_or_default() {
                    self.release(number)?;
                }
                return Ok(());
            }
            Err(problem) => {
                self.notes.say(topic, &problem);
                return Ok(());
            }
        };
        if parts.iter().all(|part| part.name.is_some()) {
            // What is wrong with one of them is said by its name.
            self.notes.forget(topic);
        }
        for Part { id, name, says } in parts {
            let what = name.map_or_else(|| topic.to_owned(), |name| named(topic, &name));
            let done = match says {
                Says::Gone => self.take_back(&id, topic)?,
                Says::Is(fields) => self.put(id, topic, &fields, now)?,
            };
            match done {
                Ok(()) => self.notes.forget(&what),
                // One line for all of them.
                Err(problem @ Problem::HomeFull) => self.notes.say("…", &problem),
                Err(problem @ Problem::DeviceFull) => {
                    let device = topic.rsplit_once('/').map_or(topic, |(place, _)| place);
                    let device = device.rsplit_once('/').map_or(device, |(place, _)| place);
                    self.notes.say(device, &problem);
                }
                Err(problem) => self.notes.say(&what, &problem),
            }
        }
        Ok(())
    }

    /// The thing `id` is not announced at `topic` any more.
    fn take_back(&mut self, id: &Id, topic: &str) -> Result<Result<(), Problem>, Refused> {
        let Some(number) = self.by_id.get(id).copied() else {
            return Ok(Ok(()));
        };
        if self
            .held
            .get(&number)
            .is_some_and(|held| held.source != topic)
        {
            return Ok(Err(Problem::OtherPlace));
        }
        if let Some(numbers) = self.by_source.get_mut(topic) {
            numbers.remove(&number);
        }
        self.remove(number)?;
        Ok(Ok(()))
    }

    /// The thing `id` was announced at `topic` as `fields` say. The inner
    /// error is why it is not shown so; if it was there before, it stays as it
    /// was.
    fn put(
        &mut self,
        id: Id,
        topic: &str,
        fields: &Map<String, Value>,
        now: Now,
    ) -> Result<Result<(), Problem>, Refused> {
        let hash = hash(fields);
        let before = self.by_id.get(&id).copied();
        if let Some(held) = before.and_then(|number| self.held.get(&number)) {
            if held.source != topic {
                return Ok(Err(Problem::OtherPlace));
            }
            if held.hash == hash {
                return Ok(Ok(()));
            }
        }
        let entity = match Entity::read(id.0, Fields(fields)) {
            Ok(entity) => entity,
            Err(problem) => return Ok(Err(problem)),
        };
        if let Some(number) = before {
            return self.change(number, entity, hash, now);
        }
        let number = self.next;
        let held = match self.newcomer(id, topic, entity, hash, number) {
            Ok(held) => held,
            Err(problem) => return Ok(Err(problem)),
        };
        self.next += 1;
        if let Some(device) = &held.device {
            *self.counts.entry(device.clone()).or_default() += 1;
        }
        let unique = (held.id.0.to_owned(), held.unique_id.clone());
        self.by_unique_id.insert(unique, number);
        self.by_id.insert(held.id.clone(), number);
        self.by_source
            .entry(topic.to_owned())
            .or_default()
            .insert(number);
        self.held.insert(number, held);
        self.add(number, now)?;
        Ok(Ok(()))
    }

    /// Something that has not been announced before, if there is room for it.
    fn newcomer(
        &self,
        id: Id,
        topic: &str,
        entity: Entity,
        hash: u64,
        number: Number,
    ) -> Result<Held, Problem> {
        let description = &entity.description;
        // Without an id of its own it is told from others by its place.
        let unique_id = description
            .unique_id
            .clone()
            .unwrap_or_else(|| format!("announced at {}", id.1));
        let unique = (id.0.to_owned(), unique_id);
        if self.by_unique_id.contains_key(&unique) {
            return Err(Problem::SameId);
        }
        let device = description.device.as_ref().and_then(device_key);
        let count = device.as_ref().and_then(|device| self.counts.get(device));
        if count.is_some_and(|count| *count >= MAX_ENTITIES_OF_A_DEVICE) {
            return Err(Problem::DeviceFull);
        }
        let is_new_device = device.is_some() && count.is_none();
        if !self.remembered.contains(&unique) {
            let entities = self.held.len() + self.remembered.len();
            if entities >= MAX_ENTITIES || (is_new_device && self.counts.len() >= MAX_DEVICES) {
                return Err(Problem::HomeFull);
            }
        }
        self.routes.check(&entity.topics(), number)?;
        Ok(Held {
            entity,
            source: topic.to_owned(),
            id,
            hash,
            unique_id: unique.1,
            device,
            entity_id: None,
            told: None,
            even: None,
            due: None,
        })
    }

    /// The announcement of the thing `number` has changed.
    fn change(
        &mut self,
        number: Number,
        mut entity: Entity,
        hash: u64,
        now: Now,
    ) -> Result<Result<(), Problem>, Refused> {
        if let Err(problem) = self.routes.check(&entity.topics(), number) {
            return Ok(Err(problem));
        }
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(Ok(()));
        };
        entity.take_over(&held.entity);
        let before = held.entity.topics();
        let is_same = held.entity.description == entity.description;
        let is_shown = held.entity_id.is_some();
        held.entity = entity;
        held.hash = hash;
        if is_shown && is_same {
            let topics = held.entity.topics();
            self.routes.listen(number, &topics, &before);
            self.show(number, now.0)?;
        } else {
            if is_shown {
                let topics = held.entity.topics();
                self.routes.listen(number, &topics, &before);
            }
            self.add(number, now)?;
        }
        Ok(Ok(()))
    }

    /// Have the thing `number` in the home, or bring what has changed about
    /// it, unless it is not to be shown.
    fn add(&mut self, number: Number, now: Now) -> Result<(), Refused> {
        let Some(held) = self.held.get(&number) else {
            return Ok(());
        };
        let is_ours = held
            .entity
            .description
            .device
            .as_ref()
            .is_none_or(|device| !self.is_native(device));
        if !is_ours {
            tracing::info!(
                target: "cave_home_mqtt_discovery",
                "the device at `{}` is shown by your hub already, so what it says about itself is \
                 not used",
                held.source
            );
        }
        if !is_ours || !held.entity.description.is_wanted {
            return self.hide(number);
        }
        let Description {
            domain,
            name,
            object_id,
            device,
            ..
        } = held.entity.description.clone();
        let unique = (domain, held.unique_id.clone());
        let new = |name: String| NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: unique.1.clone(),
            domain: unique.0.clone(),
            name,
            device: device.clone(),
        };
        let control = matches!(&*unique.0, "light" | "switch" | "cover").then(|| {
            Arc::new(Outlet {
                number,
                orders: self.orders.clone(),
            }) as Arc<dyn Control>
        });
        let is_first = held.entity_id.is_none();
        let is_known = !is_first || self.remembered.contains(&unique);
        if let Some(object_id) = object_id.filter(|_| !is_known) {
            // The home makes the id of a new thing from its name, and keeps
            // it when the name changes.
            unless_stopped(self.home.add_entity(new(object_id), control.clone()))?;
        }
        let Some(entity_id) = unless_stopped(self.home.add_entity(new(name), control))? else {
            return Ok(());
        };
        self.remembered.remove(&unique);
        self.by_entity_id.insert(entity_id.clone(), number);
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(());
        };
        held.entity_id = Some(entity_id);
        if is_first {
            held.told = None;
            let topics = held.entity.topics();
            self.routes.listen(number, &topics, &[]);
        }
        self.show(number, now.0)
    }

    /// Take the thing `number` out of the home, and remember what it is.
    fn hide(&mut self, number: Number) -> Result<(), Refused> {
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(());
        };
        let unique = (held.id.0.to_owned(), held.unique_id.clone());
        let is_known = self.remembered.remove(&unique);
        let entity_id = match held.entity_id.take() {
            Some(entity_id) => {
                let topics = held.entity.topics();
                self.routes.listen(number, &[], &topics);
                Some(entity_id)
            }
            // From before the last start.
            None if is_known => {
                let known = self.home.entities().list();
                let known = known.into_iter().find(|entity| {
                    (&*entity.platform, &entity.domain, &entity.unique_id)
                        == (PLATFORM, &unique.0, &unique.1)
                });
                known.map(|entity| entity.entity_id)
            }
            None => None,
        };
        if let Some(entity_id) = entity_id {
            self.by_entity_id.remove(&entity_id);
            unless_stopped(self.home.remove_entity(&entity_id))?;
        }
        Ok(())
    }

    /// The thing `number` is gone for good.
    fn remove(&mut self, number: Number) -> Result<(), Refused> {
        self.hide(number)?;
        self.forget(number);
        Ok(())
    }

    /// The thing `number` will be announced somewhere else. Its place in the
    /// home stays.
    fn release(&mut self, number: Number) -> Result<(), Refused> {
        if let Some(held) = self.held.get_mut(&number) {
            if let Some(entity_id) = held.entity_id.take() {
                let topics = held.entity.topics();
                self.routes.listen(number, &[], &topics);
                self.by_entity_id.remove(&entity_id);
                let unique = (held.id.0.to_owned(), held.unique_id.clone());
                self.remembered.insert(unique);
                unless_stopped(self.home.set_available(&entity_id, false))?;
            }
        }
        self.forget(number);
        Ok(())
    }

    fn forget(&mut self, number: Number) {
        let Some(held) = self.held.remove(&number) else {
            return;
        };
        if let Some(due) = held.due {
            self.due.remove(&(due, number));
        }
        if let Some(device) = held.device {
            if let Some(count) = self.counts.get_mut(&device) {
                *count -= 1;
                if *count == 0 {
                    self.counts.remove(&device);
                }
            }
        }
        self.by_unique_id
            .remove(&(held.id.0.to_owned(), held.unique_id));
        self.by_id.remove(&held.id);
    }

    /// Have the home show the thing `number` as it is now, if it has not been
    /// told too often, and note when to look at it again.
    fn show(&mut self, number: Number, now: Instant) -> Result<(), Refused> {
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(());
        };
        let mut later = held.entity.next_moment();
        let view = held.entity.view();
        if let Some(entity_id) = held
            .entity_id
            .as_ref()
            .filter(|_| held.told.as_ref() != Some(&view))
        {
            let even = held.even.map_or(now, |even| even.max(now));
            let earliest = even.checked_sub(EACH * (AT_ONCE - 1)).unwrap_or(now);
            if earliest <= now {
                let told = match view.clone() {
                    View::Away => self.home.set_available(entity_id, false),
                    View::There(state, attributes) => {
                        self.home.report(entity_id, &state, attributes)
                    }
                };
                unless_stopped(told)?;
                held.told = Some(view);
                held.even = Some(even + EACH);
            } else {
                later = Some(later.map_or(earliest, |later| later.min(earliest)));
            }
        }
        if held.due != later {
            if let Some(due) = held.due {
                self.due.remove(&(due, number));
            }
            if let Some(due) = later {
                self.due.insert((due, number));
            }
            held.due = later;
        }
        Ok(())
    }

    /// When something is to be done next.
    pub fn next_moment(&self) -> Option<Instant> {
        let first = self.due.first().map(|(due, _)| *due);
        first.into_iter().chain(self.look_at).min()
    }

    /// Do what is due.
    pub fn pass(&mut self, now: Now) -> Result<(), Refused> {
        while let Some((due, number)) = self.due.first().copied() {
            if due > now.0 {
                break;
            }
            self.due.pop_first();
            if let Some(held) = self.held.get_mut(&number) {
                held.due = None;
                held.entity.pass(now.0);
            }
            self.show(number, now.0)?;
        }
        if self.look_at.is_some_and(|look_at| look_at <= now.0) {
            self.look_at = None;
            self.look_for_native(now)?;
        }
        Ok(())
    }

    /// Something was added to the home, or removed from it.
    pub fn has_changed(&mut self, now: Instant) {
        self.look_at = self.look_at.or(Some(now + SOON));
    }

    /// The hardware addresses of the devices that the hub speaks to itself.
    fn native_addresses(&self) -> HashSet<String> {
        let devices = self.home.devices().list();
        devices
            .into_iter()
            .filter(|device| {
                let mut families = device.config_entries.iter();
                families.any(|family| NATIVE.contains(&&**family))
            })
            .flat_map(|device| device.connections)
            .filter(|(kind, _)| kind == "mac")
            .map(|(_, address)| digits(&address))
            .collect()
    }

    /// Whether `device` is one the hub speaks to itself: it has the hardware
    /// address of one, or calls itself by it, whole or by its second half.
    fn is_native(&self, device: &DeviceInfo) -> bool {
        if self.native.is_empty() {
            return false;
        }
        let macs = device.connections.iter().filter(|(kind, _)| kind == "mac");
        let names = macs
            .chain(&device.identifiers)
            .map(|(_, name)| digits(name));
        names.into_iter().any(|name| {
            self.native.contains(&name)
                || name.len() == 6 && self.native.iter().any(|native| native.ends_with(&name))
        })
    }

    /// See whether the hub speaks to other devices itself now than before.
    fn look_for_native(&mut self, now: Now) -> Result<(), Refused> {
        let native = self.native_addresses();
        if native == self.native {
            return Ok(());
        }
        self.native = native;
        let mut changed = Vec::new();
        for (number, held) in &self.held {
            let Description {
                device, is_wanted, ..
            } = &held.entity.description;
            let is_ours = device.as_ref().is_none_or(|device| !self.is_native(device));
            if (is_ours && *is_wanted) != held.entity_id.is_some() {
                changed.push(*number);
            }
        }
        for number in changed {
            self.add(number, now)?;
        }
        Ok(())
    }

    /// The things `whom` means that can be asked now. Those that cannot are
    /// named in the log.
    fn meant(&self, whom: &Whom) -> Result<Vec<Number>, AskError> {
        let is_there = |number: Number| {
            let held = self.held.get(&number);
            held.is_some_and(|held| held.entity.view() != View::Away)
        };
        match whom {
            Whom::Thing(number) => {
                if !self.held.contains_key(number) {
                    return Err(not_connected());
                }
                Ok(vec![*number])
            }
            Whom::Entity(entity_id) => {
                let number = self.by_entity_id.get(entity_id).copied();
                let number = number.ok_or_else(|| AskError::NoEntity(entity_id.clone()))?;
                if !is_there(number) {
                    return Err(not_connected());
                }
                Ok(vec![number])
            }
            Whom::All { domain } => {
                let mut all: Vec<Number> = self
                    .held
                    .iter()
                    .filter(|(number, held)| {
                        held.id.0 == *domain && held.entity_id.is_some() && is_there(**number)
                    })
                    .map(|(number, _)| *number)
                    .collect();
                all.sort_unstable();
                Ok(all)
            }
            Whom::Named {
                domain,
                service,
                entity_ids,
            } => {
                let mut named = Vec::new();
                for entity_id in entity_ids {
                    let number = self.by_entity_id.get(entity_id).copied();
                    let is_of_domain = entity_id.split_once('.').map(|(of, _)| of) == Some(domain);
                    if let Some(number) = number.filter(|number| is_of_domain && is_there(*number))
                    {
                        named.push(number);
                    } else {
                        tracing::warn!(
                            target: "cave_home_mqtt_discovery",
                            "{domain}.{service} is not possible for {entity_id}"
                        );
                    }
                }
                Ok(named)
            }
        }
    }

    /// What to tell each device that `whom` means for `wish`.
    ///
    /// # Errors
    /// None of them can be asked.
    pub fn ask(
        &self,
        whom: &Whom,
        wish: &Wish,
        now: Now,
    ) -> Result<Vec<Result<Asked, String>>, AskError> {
        let is_one = !matches!(whom, Whom::All { .. } | Whom::Named { .. });
        let mut asked = Vec::new();
        for number in self.meant(whom)? {
            let Some(held) = self.held.get(&number) else {
                continue;
            };
            let entity_id = held.entity_id.as_deref().unwrap_or_default();
            match held.entity.ask(wish, entity_id, now) {
                Ok((messages, then)) => asked.push(Ok(Asked {
                    number,
                    entity_id: entity_id.to_owned(),
                    messages,
                    then,
                })),
                Err(error) if is_one => return Err(error),
                Err(error) => asked.push(Err(format!("{entity_id}: {error}"))),
            }
        }
        Ok(asked)
    }

    /// The device of the thing `number` was told, and the home assumes that it
    /// is `then`.
    pub fn was_told(&mut self, number: Number, then: Thing, now: Instant) -> Result<(), Refused> {
        if let Some(held) = self.held.get_mut(&number) {
            held.entity.be(then);
        }
        self.show(number, now)
    }

    /// Nobody listens to the devices any more.
    pub fn leave(&self) {
        for held in self.held.values() {
            if let Some(entity_id) = &held.entity_id {
                // The home may have stopped before.
                let _ = self.home.set_available(entity_id, false);
            }
        }
    }
}

/// The error for a device that cannot be told anything at the moment.
pub fn not_connected() -> AskError {
    AskError::Unreachable("it is not connected to your home".to_owned())
}

/// The part `name` of the device at `topic`, for the log.
fn named(topic: &str, name: &str) -> String {
    let is_sign = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    if name.len() <= 64 && name.chars().all(is_sign) {
        format!("{topic} {name}")
    } else {
        topic.to_owned()
    }
}

/// What tells one device from another when its things are counted.
fn device_key(device: &DeviceInfo) -> Option<String> {
    let mut names = device.identifiers.iter().chain(&device.connections);
    names.next().map(|(kind, name)| format!("{kind} {name}"))
}

/// `address` without what stands between its digits.
fn digits(address: &str) -> String {
    let digits = address.chars().filter(char::is_ascii_alphanumeric);
    digits.map(|digit| digit.to_ascii_lowercase()).collect()
}

fn hash(fields: &Map<String, Value>) -> u64 {
    let mut hasher = DefaultHasher::new();
    Value::Object(fields.clone()).to_string().hash(&mut hasher);
    hasher.finish()
}

/// An error only if the home has stopped. Otherwise `None` stands for what the
/// home did not do: it does not know the thing any more, because somebody else
/// has removed it.
fn unless_stopped<T>(told: Result<T, Refused>) -> Result<Option<T>, Refused> {
    match told {
        Ok(told) => Ok(Some(told)),
        Err(stopped @ Refused::Stopped) => Err(stopped),
        Err(refused) => {
            tracing::debug!(target: "cave_home_mqtt_discovery", "{refused}");
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests;

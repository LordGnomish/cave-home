// SPDX-License-Identifier: Apache-2.0
//! Everything that has been announced, and what the home knows of it.

use crate::adapter::Owners;
use crate::announcement::{self, Announcement, Id, Part, Place, Says};
use crate::control::{Asked, Order, Outlet};
use crate::entity::{Description, Entity, MAX_NAMES, PLATFORM, View, device_key};
use crate::fields::{Fields, Problem};
use crate::kinds::Thing;
use crate::notes::{Notes, on_one_line};
use crate::origins::{Announced, Known};
use crate::routes::{MOST_WILDCARDS_OF_A_DEVICE, Number, Routes, is_wildcard};
use crate::template::Said;
use crate::weight;
use crate::wish::{AskError, Wish};
use cave_home_hub::{Control, DeviceEntry, DeviceInfo, Home, NewEntity, OwnEntity, Refused};
use serde_json::{Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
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
/// The most things that do not say which device they belong to.
pub const MAX_ENTITIES_WITHOUT_DEVICE: usize = 1024;

/// The most bytes that all announcements together take in the memory of the hub,
/// and those of one device ([`weight::of`]). What the home knows from before can
/// take twice as much, so that it comes back whatever has come since.
const MAX_WEIGHT: usize = 64 * 1024 * 1024;
const MAX_WEIGHT_OF_A_DEVICE: usize = MAX_WEIGHT / 4;

/// What the log knows a device by that there is no room for.
const NO_ROOM: &str = "no room: ";

/// How many rooms there can be before a device makes no new one. The household
/// can have more.
const MAX_ROOMS: usize = 64;

/// The most bytes of a message that is looked at.
const MAX_MESSAGE: usize = 1024 * 1024;

/// The most time that all who hear a message take for it together.
const LONGEST_FOR_A_MESSAGE: Duration = Duration::from_secs(1);

/// Whoever takes no longer than this hears a message also after that.
const QUICK: Duration = Duration::from_millis(2);

/// How often the home is told about one thing: twenty times at once, and then
/// five times a second. The last state is never left out.
const AT_ONCE: u32 = 20;
const EACH: Duration = Duration::from_millis(200);

/// How long after a change in the home it is looked at whose devices they are.
const SOON: Duration = Duration::from_millis(500);

/// The device families that know their devices by a name or a serial number, and
/// not by a hardware address.
const KNOWN_BY_NAME: [&str; 2] = ["opendtu", "valetudo"];

/// What says only that somebody has seen a device, and not how it is.
const SEEN: &str = "device_tracker";

/// The network of the house can keep a device out, and does not speak to it.
const NETWORK: &str = "unifi";

/// The devices that the hub speaks to itself, by what they can be known by here.
#[derive(Default, PartialEq, Eq)]
struct Native {
    /// Their hardware addresses.
    addresses: HashSet<String>,
    names: HashSet<String>,
    /// The devices of the locks that are announced here and left to another part
    /// of the home ([`Description::left_to`]), by what each is known by first.
    left: HashSet<String>,
}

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
    /// The device in that one that it belongs to, if it does.
    within: Option<String>,
    /// Its place in the home, `None` if it is not shown.
    shown: Option<Shown>,
    /// How the home shows it, `None` if it has not been told yet.
    told: Option<View>,
    /// When the home would have been told everything if it was told evenly.
    even: Option<Instant>,
    /// The same for what has changed about it.
    even_changes: Option<Instant>,
    /// How much of the memory it takes, as it is and as it is announced now.
    weight: usize,
    /// How it is announced now, while that has to wait.
    waiting: Option<Box<Newer>>,
    /// When it is looked at again.
    due: Option<Instant>,
    /// Whether the log says that another part of the home has it.
    is_said_to_be_left: bool,
    /// How long it took for the last message, `None` before the first one.
    took: Option<Duration>,
    /// Whether the log says that it takes too long.
    is_said_to_be_slow: bool,
}

/// What a thing is announced as.
struct Newer {
    entity: Entity,
    hash: u64,
    weight: usize,
}

impl Held {
    /// How much of the memory it takes, with what has to wait.
    fn whole_weight(&self) -> usize {
        self.weight + self.waiting.as_ref().map_or(0, |newer| newer.weight)
    }

    /// Whether another part of the home has it.
    const fn is_left(&self) -> bool {
        self.entity.description.left_to.is_some()
    }

    /// The kind of entity it is in the home.
    fn domain(&self) -> String {
        self.entity.description.domain.clone()
    }
}

/// A device and its things.
struct Family {
    count: usize,
    /// What it has said about itself, and what the home is told of that.
    said: DeviceInfo,
    settled: DeviceInfo,
}

/// A message that those who listen hear one after the other.
struct Hearing {
    topic: String,
    said: Said<'static>,
    listeners: VecDeque<(Number, Vec<String>)>,
    /// How long all of them have taken for it until now, and each device.
    took: Duration,
    took_each: HashMap<Option<String>, Duration>,
}

impl Hearing {
    /// Whether there is time left for `held`. When the time for the message is
    /// over, that is so for what is known to be quick, and for something new if
    /// its device has not taken long.
    fn has_time_for(&self, held: &Held) -> bool {
        let of_device = || self.took_each.get(&held.device).copied();
        let took = held.took.or_else(of_device).unwrap_or_default();
        self.took < LONGEST_FOR_A_MESSAGE || took <= QUICK
    }
}

/// The place of a thing in the home.
struct Shown {
    own: OwnEntity,
    entity_id: String,
}

pub struct Devices {
    home: Home,
    prefix: String,
    orders: mpsc::Sender<Order>,
    next: Number,
    held: HashMap<Number, Held>,
    by_id: HashMap<Id, Number>,
    by_unique_id: HashMap<(String, String), Number>,
    by_source: HashMap<String, BTreeSet<Number>>,
    /// The devices, by what each is known by first, and how many things have
    /// none.
    families: HashMap<String, Family>,
    /// The devices in a device, and how many things each has.
    within: HashMap<String, usize>,
    alone: usize,
    /// What the home knows from before and nobody has announced again yet, by
    /// domain and unique id, with the topic it was announced at. `None` where
    /// the next announcement says that.
    remembered: HashMap<Known, Option<Arc<str>>>,
    /// Whether [`announced`](Self::announced) may be different from the last
    /// time.
    pub has_moved: bool,
    pub routes: Routes,
    /// Whether locks are shown, if somebody has said that.
    pub locks: Option<bool>,
    pub owners: Owners,
    /// Whether the log says that one from before stays.
    is_said_lock: bool,
    due: BTreeSet<(Instant, Number)>,
    /// The devices the hub speaks to itself.
    native: Native,
    /// When that is looked at again.
    look_at: Option<Instant>,
    notes: Notes,
    hearing: Option<Hearing>,
    /// Whether the log says that there is no room for a device.
    is_said_no_room: bool,
    /// A message at which the tests have the hub fail.
    #[cfg(test)]
    fails_at: Option<&'static str>,
    /// How much longer than it does something takes for a message in the tests, if
    /// its unique id begins like this.
    #[cfg(test)]
    takes: Option<(&'static str, Duration)>,
}

/// What the device in a device is known by that a thing belongs to, if it does.
fn within(description: &Description) -> Option<String> {
    let device = description.device.as_ref();
    device
        .filter(|_| description.parent.is_some())
        .and_then(device_key)
}

/// What `work` makes, `None` if the hub fails at it. What a device says can be
/// something nobody has thought of, and then the others go on.
fn unless_it_fails<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

/// The topics in what a thing `says` about itself.
fn topics_in(says: &Map<String, Value>) -> impl Iterator<Item = &str> {
    let is_topic = |(name, _): &(&String, &Value)| name.ends_with("topic");
    let named = says.iter().filter(is_topic).map(|(_, topic)| topic);
    let presences = Fields(says).list("availability").unwrap_or_default();
    let presences = presences
        .into_iter()
        .filter_map(|presence| presence.get("topic"));
    named.chain(presences).filter_map(Value::as_str)
}

impl Devices {
    pub fn new(home: Home, prefix: String, orders: mpsc::Sender<Order>) -> Self {
        let known = home.entities().list();
        let ours = known
            .into_iter()
            .filter(|entity| entity.platform == PLATFORM);
        let mut devices = Self {
            remembered: ours
                .map(|entity| ((entity.domain, entity.unique_id), None))
                .collect(),
            has_moved: false,
            home,
            prefix,
            orders,
            next: 0,
            held: HashMap::new(),
            by_id: HashMap::new(),
            by_unique_id: HashMap::new(),
            by_source: HashMap::new(),
            families: HashMap::new(),
            within: HashMap::new(),
            alone: 0,
            hearing: None,
            is_said_no_room: false,
            #[cfg(test)]
            fails_at: None,
            #[cfg(test)]
            takes: None,
            routes: Routes::default(),
            locks: None,
            owners: Owners::default(),
            is_said_lock: false,
            due: BTreeSet::new(),
            native: Native::default(),
            look_at: None,
            notes: Notes::default(),
        };
        devices.native = devices.native_devices();
        devices
    }

    /// The things from before were announced at these topics. Where the household has
    /// changed the prefix since, the next announcement counts: nobody listens at the
    /// old place any more, so that no thing could move away from it.
    pub fn know(&mut self, origins: &HashMap<Known, Arc<str>>) {
        for (thing, origin) in &mut self.remembered {
            let topic = origins.get(thing);
            let topic = topic.filter(|topic| Place::read(&self.prefix, topic).is_some());
            *origin = topic.cloned();
        }
    }

    /// The things of the home with the topics they were announced at.
    pub fn announced(&self) -> Announced {
        let mut announced = Announced::new();
        let shown = self.held.values().filter(|held| held.shown.is_some());
        let shown = shown.map(|held| (&*held.source, (held.domain(), held.unique_id.clone())));
        let known = self.remembered.iter();
        let known = known.filter_map(|(thing, topic)| Some((&**topic.as_ref()?, thing.clone())));
        for (topic, thing) in shown.chain(known) {
            announced.entry(topic.to_owned()).or_default().insert(thing);
        }
        announced
    }

    /// The things from before that were announced at `topic` can be announced
    /// somewhere else.
    fn let_go(&mut self, topic: &str) {
        for origin in self.remembered.values_mut() {
            if origin.as_deref() == Some(topic) {
                *origin = None;
                self.has_moved = true;
            }
        }
    }

    /// What the thing `id` with `description` is known by in the home.
    fn unique(id: &Id, description: &Description) -> Known {
        // Without an id of its own it is told from others by its place.
        let unique_id = description.unique_id.clone();
        let unique_id = unique_id.unwrap_or_else(|| format!("announced at {}", id.1));
        (description.domain.clone(), unique_id)
    }

    /// Take in a message, with everybody who listens.
    ///
    /// # Errors
    /// The home has stopped.
    #[cfg(test)]
    pub fn hear(
        &mut self,
        topic: &str,
        payload: &[u8],
        is_kept: bool,
        now: Now,
    ) -> Result<(), Refused> {
        self.open(topic, payload, is_kept, now)?;
        while self.is_hearing() {
            self.hear_next(now)?;
        }
        Ok(())
    }

    /// Take in a message. Those who listen hear it one after the other, with
    /// [`hear_next`](Self::hear_next).
    ///
    /// # Errors
    /// The home has stopped.
    pub fn open(
        &mut self,
        topic: &str,
        payload: &[u8],
        is_kept: bool,
        now: Now,
    ) -> Result<(), Refused> {
        if let Some(place) = Place::read(&self.prefix, topic) {
            let read = std::str::from_utf8(payload)
                .map_err(|_| Problem::NotReadable)
                .and_then(|payload| {
                    unless_it_fails(|| announcement::read(place, payload))
                        .unwrap_or(Err(Problem::Failed))
                })
                .and_then(|read| {
                    let is_its_own = self.is_its_own(topic, &read);
                    is_its_own.then_some(read).ok_or(Problem::NotItsOwn)
                });
            self.announce(topic, read, now)?;
        }
        let listeners = self.routes.listeners(topic, is_kept);
        if listeners.is_empty() || payload.len() > MAX_MESSAGE {
            return Ok(());
        }
        if let Ok(text) = std::str::from_utf8(payload) {
            self.hearing = Some(Hearing {
                topic: topic.to_owned(),
                // Read once for all of them.
                said: Said::new(text.to_owned(), is_kept),
                listeners: listeners.into(),
                took: Duration::ZERO,
                took_each: HashMap::new(),
            });
        }
        Ok(())
    }

    /// Whether what was announced on `topic` is about nothing that belongs to somebody
    /// else.
    fn is_its_own(&self, topic: &str, read: &Announcement) -> bool {
        let Announcement::Parts(parts) = read else {
            return true;
        };
        let says = parts.iter().filter_map(|part| match &part.says {
            Says::Is(says) => Some(says),
            Says::Gone => None,
        });
        let mut topics = says.flat_map(topics_in);
        topics.all(|other| self.owners.is_same(topic, other))
    }

    /// Whether somebody has still to hear the last message.
    pub const fn is_hearing(&self) -> bool {
        self.hearing.is_some()
    }

    /// Have the next one hear it.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn hear_next(&mut self, now: Now) -> Result<(), Refused> {
        let Some(mut hearing) = self.hearing.take() else {
            return Ok(());
        };
        let Some((number, filters)) = hearing.listeners.pop_front() else {
            return Ok(());
        };
        let Some(held) = self.held.get_mut(&number) else {
            self.go_on(hearing);
            return Ok(());
        };
        if !hearing.has_time_for(held) {
            self.go_on(hearing);
            self.say_that_it_is_slow(number);
            return Ok(());
        }
        let Hearing { topic, said, .. } = &hearing;
        let entity_id = held.shown.as_ref().map(|shown| &*shown.entity_id);
        let entity_id = entity_id.unwrap_or_default();
        let entity = &mut held.entity;
        let begun = Instant::now();
        let heard = unless_it_fails(|| {
            #[cfg(test)]
            assert_ne!(self.fails_at, Some(&*said.text));
            entity.hear(topic, said, entity_id, now, |filter| {
                filters.iter().any(|known| known == filter)
            });
        });
        let took = begun.elapsed();
        #[cfg(test)]
        let took = match self.takes {
            Some((name, longer)) if held.unique_id.starts_with(name) => took + longer,
            _ => took,
        };
        held.took = Some(took);
        hearing.took += took;
        *hearing.took_each.entry(held.device.clone()).or_default() += took;
        self.go_on(hearing);
        if heard.is_none() {
            self.set_aside(number)
        } else {
            self.show(number, now.0)
        }
    }

    /// The next ones hear the message, if there are any.
    fn go_on(&mut self, hearing: Hearing) {
        if !hearing.listeners.is_empty() {
            self.hearing = Some(hearing);
        }
    }

    /// Say once for each device that it takes too long.
    fn say_that_it_is_slow(&mut self, number: Number) {
        let held = self.held.get(&number);
        let Some(held) = held.filter(|held| !held.is_said_to_be_slow) else {
            return;
        };
        let is_said = self.held.values().any(|other| {
            let is_same = other.device.is_some() && other.device == held.device;
            other.is_said_to_be_slow && (is_same || other.source == held.source)
        });
        if !is_said {
            tracing::warn!(
                target: "cave_home_mqtt_discovery",
                "your hub takes too long to read what the device at `{}` says, so a part of it can \
                 be out of date in your home",
                on_one_line(&held.source)
            );
        }
        if let Some(held) = self.held.get_mut(&number) {
            held.is_said_to_be_slow = true;
        }
    }

    /// The thing `number` is not announced at `topic` any more.
    fn leave_place(&mut self, topic: &str, number: Number) {
        if let Some(numbers) = self.by_source.get_mut(topic) {
            numbers.remove(&number);
            if numbers.is_empty() {
                self.by_source.remove(topic);
            }
        }
    }

    /// The hub has failed at what the thing `number` said. It is not available
    /// until it is announced again, and the others go on.
    fn set_aside(&mut self, number: Number) -> Result<(), Refused> {
        if let Some(held) = self.held.get(&number) {
            let source = held.source.clone();
            self.notes.say(&source, &Problem::Failed);
            self.leave_place(&source, number);
        }
        self.release(number)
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
                self.let_go(topic);
                return Ok(());
            }
            Ok(Announcement::Moves) => {
                self.notes.forget_all(topic);
                for number in self.by_source.remove(topic).unwrap_or_default() {
                    self.release(number)?;
                }
                self.let_go(topic);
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
                Err(ref problem @ Problem::NoRoom(ref device)) => {
                    // One line for a device, wherever it says what it has.
                    let device = device.as_ref().unwrap_or(&what);
                    let whole = format!("{NO_ROOM}{device}");
                    self.notes.say_for(&whole, topic, problem);
                    self.is_said_no_room = true;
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
        self.leave_place(topic, number);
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
        if let Some(held) = before.and_then(|number| self.held.get_mut(&number)) {
            if held.source != topic {
                return Ok(Err(Problem::OtherPlace));
            }
            if held.hash == hash {
                held.waiting = None;
                return Ok(Ok(()));
            }
        }
        let read = unless_it_fails(|| Entity::read(id.0, Fields(fields)));
        let entity = match read.unwrap_or(Err(Problem::Failed)) {
            Ok(entity) => entity,
            Err(problem) => return Ok(Err(problem)),
        };
        if before.is_none() {
            let known = self.remembered.get(&Self::unique(&id, &entity.description));
            if let Some(origin) = known
                .and_then(Option::as_deref)
                .filter(|from| *from != topic)
            {
                return Ok(Err(Problem::KnownFrom(on_one_line(origin))));
            }
        }
        // One that another part of the home has is left to that, and with it the rest
        // of its device.
        let is_left = entity.description.left_to.is_some();
        if id.0 == "lock" && !is_left && !self.shows_lock(&id, &entity, topic) {
            // Whoever has said no need not read how to say yes.
            let is_news = self.locks.is_none();
            return Ok(if is_news { Err(Problem::Lock) } else { Ok(()) });
        }
        let newer = Newer {
            entity,
            hash,
            weight: weight::of(topic, &id, fields),
        };
        if let Some(number) = before {
            return self.change_in_time(number, newer, now);
        }
        let number = self.next;
        let held = match self.newcomer(id, topic, newer) {
            Ok(held) => held,
            Err(problem) => return Ok(Err(problem)),
        };
        self.next += 1;
        self.count(held.device.as_ref(), held.entity.description.whole_device());
        self.count_within(held.within.as_ref());
        let unique = (held.domain(), held.unique_id.clone());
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

    /// Whether the lock `entity` is in the home: if somebody wants it, and if nobody has
    /// said anything and it was there before. The door that a rule locks in the evening
    /// would stay open otherwise. The log says what to write.
    fn shows_lock(&mut self, id: &Id, entity: &Entity, topic: &str) -> bool {
        if let Some(is_wanted) = self.locks {
            return is_wanted;
        }
        let held = self.by_id.get(id).and_then(|number| self.held.get(number));
        if held.is_some_and(|held| held.shown.is_some()) {
            return true;
        }
        let unique = Self::unique(id, &entity.description);
        let is_old = self.remembered.contains_key(&unique);
        if is_old && !std::mem::replace(&mut self.is_said_lock, true) {
            tracing::warn!(
                target: "cave_home_mqtt_discovery",
                "the lock at `{topic}` was in your home before, so it stays: locks that introduce \
                 themselves have not been tried with a real one yet; write `locks: true` below \
                 `mqtt:` in configuration.yaml if you want it, and `locks: false` if not"
            );
        }
        is_old
    }

    /// Something that has not been announced before, if there is room for it.
    fn newcomer(&self, id: Id, topic: &str, newer: Newer) -> Result<Held, Problem> {
        let Newer {
            mut entity,
            hash,
            weight,
        } = newer;
        let description = &mut entity.description;
        let unique = Self::unique(&id, description);
        if let Some(other) = self.by_unique_id.get(&unique) {
            let other = self.held.get(other).filter(|held| held.source != topic);
            let other = other.map(|held| Problem::KnownFrom(on_one_line(&held.source)));
            return Err(other.unwrap_or(Problem::SameId));
        }
        let is_known = self.remembered.contains_key(&unique);
        // One the household has already is not taken away from it.
        description.is_wanted |= is_known;
        let device = description.whole_device().and_then(device_key);
        let within = within(description);
        self.check_room(device.as_ref(), is_known)?;
        if !is_known {
            self.check_devices(device.as_ref(), within.as_ref())?;
        }
        if !is_known && self.held.len() + self.remembered.len() >= MAX_ENTITIES {
            return Err(Problem::HomeFull);
        }
        self.check_weight(weight, device.as_ref(), is_known)?;
        let topics = entity.topics();
        self.check_topics(&topics, device.as_ref(), None)?;
        Ok(Held {
            weight,
            entity,
            source: topic.to_owned(),
            id,
            hash,
            unique_id: unique.1,
            device,
            within,
            shown: None,
            told: None,
            even: None,
            even_changes: None,
            waiting: None,
            due: None,
            is_said_to_be_left: false,
            took: None,
            is_said_to_be_slow: false,
        })
    }

    /// Whether there is room for `device` and the one `within` it, if the home
    /// does not have them.
    fn check_devices(
        &self,
        device: Option<&String>,
        within: Option<&String>,
    ) -> Result<(), Problem> {
        let new = [
            device.is_some_and(|device| !self.families.contains_key(device)),
            within.is_some_and(|within| !self.within.contains_key(within)),
        ];
        let new = new.into_iter().filter(|is_new| *is_new).count();
        if new > 0 && self.families.len() + self.within.len() + new > MAX_DEVICES {
            return Err(Problem::HomeFull);
        }
        Ok(())
    }

    /// Whether there is room for one more thing of `device`.
    fn check_room(&self, device: Option<&String>, is_known: bool) -> Result<(), Problem> {
        let Some(device) = device else {
            return if is_known || self.alone < MAX_ENTITIES_WITHOUT_DEVICE {
                Ok(())
            } else {
                Err(Problem::DeviceFull)
            };
        };
        match self.families.get(device) {
            Some(family) if family.count >= MAX_ENTITIES_OF_A_DEVICE => Err(Problem::DeviceFull),
            _ => Ok(()),
        }
    }

    /// Whether there is room for `weight` more of `device`.
    fn check_weight(
        &self,
        weight: usize,
        device: Option<&String>,
        is_known: bool,
    ) -> Result<(), Problem> {
        let times = if is_known { 2 } else { 1 };
        let (mut all, mut own) = (weight, weight);
        for held in self.held.values() {
            let weight = held.whole_weight();
            all += weight;
            own += if held.device.as_ref() == device {
                weight
            } else {
                0
            };
        }
        if all > times * MAX_WEIGHT || own > times * MAX_WEIGHT_OF_A_DEVICE {
            return Err(Problem::NoRoom(device.cloned()));
        }
        Ok(())
    }

    /// Whether there is room for the thing `number` of `device` to listen to
    /// `topics`.
    fn check_topics(
        &self,
        topics: &[String],
        device: Option<&String>,
        number: Option<Number>,
    ) -> Result<(), Problem> {
        let own = topics.iter().filter(|topic| is_wildcard(topic)).count();
        if own > 0 {
            let others = self
                .held
                .iter()
                .filter(|(other, held)| Some(**other) != number && held.device.as_ref() == device);
            let topics = others.flat_map(|(_, held)| held.entity.topics());
            let others = topics.filter(|topic| is_wildcard(topic));
            if own + others.count() > MOST_WILDCARDS_OF_A_DEVICE {
                return Err(Problem::ListenersFull);
            }
        }
        self.routes.check(topics)
    }

    /// Count one more thing of `device`, which has said `info` about itself.
    fn count(&mut self, device: Option<&String>, info: Option<&DeviceInfo>) {
        let Some((device, info)) = device.zip(info) else {
            self.alone += 1;
            return;
        };
        if let Some(family) = self.families.get_mut(device) {
            family.count += 1;
        } else {
            let family = Family {
                count: 1,
                said: info.clone(),
                settled: self.settle(info.clone()),
            };
            self.families.insert(device.clone(), family);
        }
    }

    /// Count one more thing of a device in a device.
    fn count_within(&mut self, within: Option<&String>) {
        if let Some(within) = within {
            *self.within.entry(within.clone()).or_default() += 1;
        }
    }

    /// The same for one less.
    fn uncount_within(&mut self, within: Option<&String>) {
        let Some((within, count)) = within.and_then(|within| self.within.remove_entry(within))
        else {
            return;
        };
        if count > 1 {
            self.within.insert(within, count - 1);
        }
    }

    /// The same for one less.
    fn uncount(&mut self, device: Option<&String>) {
        let Some(device) = device else {
            self.alone -= 1;
            return;
        };
        if let Some(family) = self.families.get_mut(device) {
            family.count -= 1;
            if family.count == 0 {
                self.families.remove(device);
            }
        }
    }

    /// `device` as the home has it, if it does.
    fn known(&self, device: &DeviceInfo) -> Option<DeviceEntry> {
        self.home.devices().find(device)
    }

    /// The room `device` is in, or will be once the home knows it.
    fn room(&self, device: &DeviceInfo) -> Option<String> {
        let Some(known) = self.known(device) else {
            return device.suggested_area.clone();
        };
        Some(self.home.areas().get(&known.area_id?)?.name)
    }

    /// `device` as the home is told. The home keeps every name it has ever
    /// heard for a device, and every room, so there is an end to both.
    fn settle(&self, mut device: DeviceInfo) -> DeviceInfo {
        if let Some(known) = self.known(&device) {
            for (names, known) in [
                (&mut device.identifiers, &known.identifiers),
                (&mut device.connections, &known.connections),
            ] {
                let mut room = MAX_NAMES.saturating_sub(known.len());
                names.retain(|name| {
                    let is_new = !known.contains(name);
                    let has_room = !is_new || room > 0;
                    room -= usize::from(is_new && has_room);
                    has_room
                });
            }
        }
        device.suggested_area = device.suggested_area.filter(|room| {
            let rooms = self.home.areas().list();
            let is_room = |known: &str| known.to_lowercase() == room.to_lowercase();
            rooms.len() < MAX_ROOMS || rooms.iter().any(|known| is_room(&known.name))
        });
        device
    }

    /// The same as the last time, if it has said the same.
    fn settled(&mut self, key: Option<&String>, device: DeviceInfo) -> DeviceInfo {
        let known = key.and_then(|key| self.families.get(key));
        if let Some(family) = known.filter(|family| family.said == device) {
            return family.settled.clone();
        }
        let settled = self.settle(device.clone());
        if let Some(family) = key.and_then(|key| self.families.get_mut(key)) {
            family.said = device;
            family.settled = settled.clone();
        }
        settled
    }

    /// The announcement of the thing `number` has changed. One that changes all
    /// the time does so as often as the home is told about a thing.
    fn change_in_time(
        &mut self,
        number: Number,
        newer: Newer,
        now: Now,
    ) -> Result<Result<(), Problem>, Refused> {
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(Ok(()));
        };
        if held.waiting.is_none() {
            if let Ok(even) = in_time(held.even_changes, now.0) {
                held.even_changes = Some(even);
                return self.change(number, newer, now);
            }
        }
        // The latest one counts, if there is room for it beside the one that is
        // shown.
        let before = held.waiting.take();
        let device = held.device.clone();
        let checked = self.check_weight(newer.weight, device.as_ref(), false);
        if let Some(held) = self.held.get_mut(&number) {
            held.waiting = match checked {
                Ok(()) => Some(Box::new(newer)),
                Err(_) => before,
            };
        }
        if let Err(problem) = checked {
            return Ok(Err(problem));
        }
        self.show(number, now.0)?;
        Ok(Ok(()))
    }

    /// The announcement of the thing `number` has changed.
    fn change(
        &mut self,
        number: Number,
        newer: Newer,
        now: Now,
    ) -> Result<Result<(), Problem>, Refused> {
        let Newer {
            mut entity,
            hash,
            weight,
        } = newer;
        let Some(held) = self.held.get(&number) else {
            return Ok(Ok(()));
        };
        let device = entity.description.whole_device().and_then(device_key);
        let within = within(&entity.description);
        let is_other = held.device != device;
        let is_elsewhere = held.within != within;
        // What the household has is not taken away from it by a device.
        entity.description.is_wanted |= held.shown.is_some();
        let checked = if is_other {
            self.check_room(device.as_ref(), false)
        } else {
            Ok(())
        };
        let checked = checked.and_then(|()| {
            if is_other || is_elsewhere {
                self.check_devices(device.as_ref(), within.as_ref())
            } else {
                Ok(())
            }
        });
        // It can always become smaller.
        let more = weight.saturating_sub(held.weight);
        let checked = checked.and_then(|()| {
            if is_other {
                self.check_weight(weight, device.as_ref(), false)
            } else if more > 0 {
                self.check_weight(more, device.as_ref(), false)
            } else {
                Ok(())
            }
        });
        let topics = entity.topics();
        let checked =
            checked.and_then(|()| self.check_topics(&topics, device.as_ref(), Some(number)));
        if let Err(problem) = checked {
            return Ok(Err(problem));
        }
        if is_other {
            let before = held.device.clone();
            self.count(device.as_ref(), entity.description.whole_device());
            self.uncount(before.as_ref());
        }
        if is_elsewhere {
            let before = self.held.get(&number).and_then(|held| held.within.clone());
            self.count_within(within.as_ref());
            self.uncount_within(before.as_ref());
        }
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(Ok(()));
        };
        if held.is_left() && entity.description.left_to.is_none() {
            held.is_said_to_be_left = false;
            self.look_at = self.look_at.or_else(|| Some(now.0 + SOON));
        }
        held.device = device;
        held.within = within;
        entity.take_over(&held.entity);
        let before = held.entity.topics();
        let is_same = held.entity.description == entity.description;
        let is_shown = held.shown.is_some();
        held.entity = entity;
        held.hash = hash;
        held.weight = weight;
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
        let description = held.entity.description.clone();
        let unique_id = held.unique_id.clone();
        let key = held.device.clone();
        let is_shown = self.is_ours(held) && held.entity.description.is_wanted;
        if held.is_left() {
            // The others of its device follow.
            self.look_at = self.look_at.or_else(|| Some(now.0 + SOON));
            self.say_that_it_is_left(number);
        } else if !self.is_ours(held) && !self.is_of_one_left(held) {
            tracing::info!(
                target: "cave_home_mqtt_discovery",
                "the device at `{}` is shown by your hub already, so what it says about itself is \
                 not used",
                held.source
            );
        }
        if !is_shown {
            return self.hide(number);
        }
        let Description {
            domain,
            name,
            object_id,
            device,
            parent,
            ..
        } = description;
        let unique = (domain, unique_id);
        let device = if let Some((device, parent)) = device.clone().zip(parent.as_ref()) {
            // It is in the room of the device it is a part of.
            let suggested_area = self.room(parent);
            Some(self.settle(DeviceInfo {
                suggested_area,
                ..device
            }))
        } else {
            device.map(|device| self.settled(key.as_ref(), device))
        };
        // The first id says where it is, and what it is a part of.
        let room = device.as_ref().and_then(|device| self.room(device));
        let object_id = object_id.or_else(|| {
            let parent = parent.and_then(|parent| parent.name);
            let is_more = room.is_some() || parent.is_some();
            let words: Vec<String> = room.into_iter().chain(parent).collect();
            is_more.then(|| format!("{} {name}", words.join(" ")))
        });
        let Some(held) = self.held.get(&number) else {
            return Ok(());
        };
        let new = |name: String| NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: unique.1.clone(),
            domain: unique.0.clone(),
            name,
            device: device.clone(),
        };
        let only_says = ["binary_sensor", "sensor", "event"].contains(&&*unique.0);
        let control = (!only_says).then(|| {
            Arc::new(Outlet {
                number,
                orders: self.orders.clone(),
            }) as Arc<dyn Control>
        });
        let is_first = held.shown.is_none();
        let is_known = !is_first || self.remembered.contains_key(&unique);
        if let Some(object_id) = object_id.filter(|_| !is_known) {
            // The home makes the id of a new thing from its name, and keeps
            // it when the name changes.
            unless_stopped(self.home.add_entity(new(object_id), control.clone()))?;
        }
        let Some(own) = unless_stopped(self.home.add(new(name), control))? else {
            return Ok(());
        };
        self.remembered.remove(&unique);
        self.has_moved |= is_first;
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(());
        };
        let entity_id = own.id().unwrap_or_default();
        held.shown = Some(Shown { own, entity_id });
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
        let unique = (held.domain(), held.unique_id.clone());
        let is_known = self.remembered.remove(&unique).is_some();
        self.has_moved |= is_known || held.shown.is_some();
        let own = match held.shown.take() {
            Some(shown) => {
                let topics = held.entity.topics();
                self.routes.listen(number, &[], &topics);
                Some(shown.own)
            }
            // From before the last start.
            None if is_known => {
                let mut known = self.home.own_entities(PLATFORM).into_iter();
                known.find(|own| (own.domain(), own.unique_id()) == (&unique.0, &unique.1))
            }
            None => None,
        };
        if let Some(own) = own {
            unless_stopped(own.remove())?;
        }
        Ok(())
    }

    /// The thing `number` is gone for good.
    fn remove(&mut self, number: Number) -> Result<(), Refused> {
        self.hide(number)?;
        self.forget(number);
        Ok(())
    }

    /// The thing `number` has to be announced once more, at the same topic. Its
    /// place in the home stays.
    fn release(&mut self, number: Number) -> Result<(), Refused> {
        if let Some(held) = self.held.get_mut(&number) {
            if let Some(shown) = held.shown.take() {
                let topics = held.entity.topics();
                self.routes.listen(number, &[], &topics);
                let unique = (held.domain(), held.unique_id.clone());
                let source = held.source.as_str().into();
                self.remembered.insert(unique, Some(source));
                unless_stopped(shown.own.set_available(false))?;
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
        if held.is_left() {
            // What else its device has can come back.
            self.look_at = self.look_at.or_else(|| Some(Instant::now()));
        }
        self.uncount(held.device.as_ref());
        self.uncount_within(held.within.as_ref());
        self.by_unique_id.remove(&(held.domain(), held.unique_id));
        self.by_id.remove(&held.id);
        // Said again when it is full again, and not in between.
        if self.is_said_no_room {
            let all: usize = self.held.values().map(Held::whole_weight).sum();
            if all < MAX_WEIGHT / 2 {
                self.is_said_no_room = false;
                self.notes.forget_all(NO_ROOM);
            }
        }
    }

    /// Have the home show the thing `number` as it is now, if it has not been
    /// told too often, and note when to look at it again.
    fn show(&mut self, number: Number, now: Instant) -> Result<(), Refused> {
        let Some(held) = self.held.get_mut(&number) else {
            return Ok(());
        };
        let mut later = held.entity.next_moment();
        let view = held.entity.view();
        if let Some(Shown { own, .. }) = held
            .shown
            .as_ref()
            .filter(|_| held.told.as_ref() != Some(&view))
        {
            let in_time = in_time(held.even, now);
            if let Ok(even) = in_time {
                let told = match view.clone() {
                    View::Away => own.set_available(false),
                    View::There(state, attributes) => own.report(&state, attributes),
                };
                unless_stopped(told)?;
                held.told = Some(view);
                held.even = Some(even);
            }
            later = later.into_iter().chain(in_time.err()).min();
        }
        if held.waiting.is_some() {
            let moment = in_time(held.even_changes, now).err().unwrap_or(now);
            later = Some(later.map_or(moment, |later| later.min(moment)));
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
                let even = in_time(held.even_changes, now.0);
                if let Some((even, change)) = even.ok().zip(held.waiting.take_if(|_| even.is_ok()))
                {
                    held.even_changes = Some(even);
                    let source = held.source.clone();
                    if let Err(problem) = self.change(number, *change, now)? {
                        self.notes.say(&source, &problem);
                    }
                    continue;
                }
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
        self.look_at = self.look_at.or_else(|| Some(now + SOON));
    }

    /// The devices that the hub speaks to itself now.
    fn native_devices(&self) -> Native {
        let is_lock = |held: &&Held| held.is_left() && held.id.0 == "lock";
        let left = self.held.values().filter(is_lock);
        let mut native = Native {
            left: left.filter_map(|held| held.device.clone()).collect(),
            ..Native::default()
        };
        // By the device: whether its family has names for it.
        let mut own: HashMap<String, bool> = HashMap::new();
        for entity in self.home.entities().list() {
            let knows_nothing = [PLATFORM, NETWORK].contains(&&*entity.platform);
            if knows_nothing || entity.domain == SEEN {
                continue;
            }
            if let Some(device) = entity.device_id {
                *own.entry(device).or_default() |= KNOWN_BY_NAME.contains(&&*entity.platform);
            }
        }
        for (id, has_name) in own {
            let Some(device) = self.home.devices().get(&id) else {
                continue;
            };
            let macs = device.connections.iter().filter(|(kind, _)| kind == "mac");
            let addresses = macs.map(|(_, address)| digits(address));
            native.addresses.extend(addresses);
            if has_name {
                let names = device.identifiers.into_iter().map(|(_, name)| name);
                native.names.extend(names);
            }
        }
        native
    }

    /// Whether the thing `held` is to be shown from here, and not by another part
    /// of the home.
    fn is_ours(&self, held: &Held) -> bool {
        let description = &held.entity.description;
        !held.is_left()
            && !self.is_of_one_left(held)
            && !description.is_of(|device| self.is_native(device))
    }

    /// Whether the lock of its device is left to another part of the home.
    fn is_of_one_left(&self, held: &Held) -> bool {
        let device = held.device.as_ref();
        device.is_some_and(|device| self.native.left.contains(device))
    }

    /// Say once for each device that another part of the home has it.
    fn say_that_it_is_left(&mut self, number: Number) {
        let Some(held) = self.held.get(&number) else {
            return;
        };
        let is_said = self.held.values().any(|other| {
            let is_same = other.device.is_some() && other.device == held.device;
            other.is_said_to_be_left && (is_same || other.id == held.id)
        });
        if let Some(part) = held.entity.description.left_to.filter(|_| !is_said) {
            tracing::info!(
                target: "cave_home_mqtt_discovery",
                "the device at `{}` is left to `{part}`, the part of your home that has such locks",
                held.source
            );
        }
        if let Some(held) = self.held.get_mut(&number) {
            held.is_said_to_be_left = true;
        }
    }

    /// Whether `device` is one the hub speaks to itself: it has the name or the
    /// hardware address of one, or calls itself by the address, whole or by its
    /// second half.
    fn is_native(&self, device: &DeviceInfo) -> bool {
        let Native {
            addresses, names, ..
        } = &self.native;
        if device
            .identifiers
            .iter()
            .any(|(_, name)| names.contains(name))
        {
            return true;
        }
        let macs = device.connections.iter().filter(|(kind, _)| kind == "mac");
        let mut called = macs
            .chain(&device.identifiers)
            .map(|(_, name)| digits(name));
        !addresses.is_empty()
            && called.any(|name| {
                addresses.contains(&name)
                    || name.len() == 6 && addresses.iter().any(|native| native.ends_with(&name))
            })
    }

    /// See whether the hub speaks to other devices itself now than before.
    fn look_for_native(&mut self, now: Now) -> Result<(), Refused> {
        let native = self.native_devices();
        if native == self.native {
            return Ok(());
        }
        self.native = native;
        let mut changed = Vec::new();
        for (number, held) in &self.held {
            let is_wanted = held.entity.description.is_wanted;
            if (self.is_ours(held) && is_wanted) != held.shown.is_some() {
                changed.push(*number);
            }
        }
        for number in changed {
            self.add(number, now)?;
        }
        Ok(())
    }

    /// What to tell the device of the thing `number` for `wish`.
    ///
    /// # Errors
    /// It cannot do that, or it is not there.
    pub fn ask(&self, number: Number, wish: &Wish, now: Now) -> Result<Asked, AskError> {
        let held = self.held.get(&number);
        let there = held.filter(|held| held.entity.view() != View::Away);
        let Held {
            entity,
            shown,
            source,
            ..
        } = there.ok_or_else(not_connected)?;
        let shown = shown.as_ref().ok_or_else(not_connected)?;
        let asked = unless_it_fails(|| entity.ask(wish, &shown.entity_id, now));
        let (messages, then) = asked.unwrap_or(Err(AskError::Template))?;
        // The other one may have a sign-in of its own since then.
        let mut topics = messages.iter().map(|message| &*message.topic);
        if !topics.all(|topic| self.owners.is_same(source, topic)) {
            return Err(not_connected());
        }
        Ok(Asked {
            number,
            messages,
            then,
        })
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
            if let Some(shown) = &held.shown {
                // The home may have stopped before.
                let _ = shown.own.set_available(false);
            }
        }
    }
}

/// Whether something can be told about a thing at `now` that would have been told
/// everything at `even` if it was told evenly: when that is now, or else the
/// moment from which on it can.
fn in_time(even: Option<Instant>, now: Instant) -> Result<Instant, Instant> {
    let even = even.map_or(now, |even| even.max(now));
    let earliest = even.checked_sub(EACH * (AT_ONCE - 1)).unwrap_or(now);
    if earliest <= now {
        Ok(even + EACH)
    } else {
        Err(earliest)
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

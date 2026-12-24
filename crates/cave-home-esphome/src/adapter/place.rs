// SPDX-License-Identifier: Apache-2.0
//! The things of one device in the home: which there are, and how they are.

use super::entities::{Identity, Thing, ThingKey, describe, is_called, unique_id_apart};
use super::line::{Line, Way};
use super::session::Introduction;
use super::{PLATFORM, TARGET};
use crate::messages::{Listed, State};
use cave_home_hub::{Command, ControlError, Home, NewEntity, OwnEntity, Refused};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// How often something that changes all the time is shown. Each change is one
/// for the rules, the pages and the history.
const EACH: Duration = Duration::from_secs(1);
/// How far ahead of that it can be: ten changes in a row are shown at once.
const AHEAD: Duration = Duration::from_secs(9);

/// Something that a device does, in the home.
struct Shown {
    thing: Thing,
    own: OwnEntity,
    /// Until when its changes would last if there were one in each [`EACH`].
    lasts_until: Instant,
}

/// The things of one device.
pub struct Place {
    home: Home,
    line: Arc<Line>,
    /// By what the device calls them in its messages.
    things: HashMap<ThingKey, Shown>,
    /// What has changed and is not shown yet, and when it will be.
    held: HashMap<ThingKey, Instant>,
    /// What belongs to devices that were here before. It is away when nobody is
    /// there to look for them any more.
    others: BTreeMap<(String, String), OwnEntity>,
    /// Whether the log says that two things cannot be told apart, or that some
    /// are not shown.
    is_said_alike: bool,
    is_said_unknown: bool,
    locks: Locks,
}

/// What becomes of the locks of a device.
struct Locks {
    /// What somebody has said, `None` if nothing.
    are_wanted: Option<bool>,
    /// Whether the log says that one is not shown, and that one from before is.
    is_said_new: bool,
    is_said_old: bool,
}

impl Place {
    pub fn new(home: Home, line: Arc<Line>, locks: Option<bool>) -> Self {
        Self {
            home,
            line,
            things: HashMap::new(),
            held: HashMap::new(),
            others: BTreeMap::new(),
            is_said_alike: false,
            is_said_unknown: false,
            locks: Locks {
                are_wanted: locks,
                is_said_new: false,
                is_said_old: false,
            },
        }
    }

    /// Another device than before is here, and is reached by `line`.
    pub fn is_for_another(&mut self, line: Arc<Line>) {
        self.line = line;
        self.held.clear();
        let things = self.things.drain();
        self.others.extend(things.map(|(_, Shown { own, .. })| {
            let name = (own.domain().to_owned(), own.unique_id().to_owned());
            (name, own)
        }));
    }

    /// The device at `host`, which is `who`, has introduced itself. The home has
    /// exactly what it does from now on: what it does not do any more is removed.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn settle(
        &mut self,
        host: &str,
        who: Identity,
        introduction: Introduction,
    ) -> Result<(), Refused> {
        let mut before = std::mem::take(&mut self.things);
        self.held.clear();
        let version = introduction.version;
        let mut unique = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut found = Vec::new();
        let own = self.home.own_entities(PLATFORM);
        let known = |domain: &str, id: &str| {
            let mut own = own.iter();
            own.find(|own| own.domain() == domain && own.unique_id() == id)
        };
        let things = introduction.things.into_iter();
        let things = things.filter(|listed| !listed.is_disabled_by_default());
        let things: Vec<_> = things
            .map(|listed| {
                let entity = describe(&listed, &introduction.info, who);
                let apart = unique_id_apart(&listed, who);
                (listed, entity, apart)
            })
            .collect();
        // Several of them can come to the same id. The home knows one of them by
        // it, and that one need not be the first in the list.
        let mut owners = BTreeMap::new();
        for (listed, entity, apart) in &things {
            let before = known(&entity.domain, &entity.unique_id).and_then(OwnEntity::name);
            if before.is_some_and(|before| is_called(listed, entity, &before)) {
                let name = (entity.domain.clone(), entity.unique_id.clone());
                owners.entry(name).or_insert_with(|| apart.clone());
            }
        }
        for (listed, mut entity, apart) in things {
            let name = (entity.domain.clone(), entity.unique_id.clone());
            let is_of_another = owners.get(&name).is_some_and(|owner| *owner != apart);
            let is_alone = names.insert(apart.clone());
            // It keeps that id, also when the other one is gone. Which of two
            // with one name is which, nobody knows.
            if (unique.contains(&name) || is_of_another) && is_alone
                || known(&entity.domain, &apart).is_some()
            {
                entity.unique_id = apart;
            }
            if matches!(listed, Listed::Lock(_)) && !self.shows_lock(host, &entity) {
                continue;
            }
            if unique.insert((entity.domain.clone(), entity.unique_id.clone())) {
                found.push((entity, Thing::new(listed, version)));
            } else {
                self.note_alike(host);
            }
        }
        self.remove_all_but(who, &unique)?;

        for (entity, mut thing) in found {
            let key = thing.key();
            let line = self.line.clone();
            let way = || Arc::new(Way { key, line }) as _;
            let control = thing.can_be_asked().then(way);
            let own = self.home.add(entity, control)?;
            // The same key can stand for something else now.
            let before = before.remove(&key);
            if let Some(before) = before.filter(|shown| shown.own.unique_id() == own.unique_id()) {
                thing.goes_on_from(before.thing);
            }
            let lasts_until = Instant::now();
            let shown = Shown {
                thing,
                own,
                lasts_until,
            };
            self.things.insert(key, shown);
        }
        if introduction.unknown > 0 {
            self.note_unknown(host, introduction.unknown);
        }
        for shown in self.things.values() {
            show(shown)?;
        }
        Ok(())
    }

    /// Remove what the home knows of the device `who` and is not in `unique`. It
    /// may have been here under its own address before.
    fn remove_all_but(
        &self,
        who: Identity,
        unique: &BTreeSet<(String, String)>,
    ) -> Result<(), Refused> {
        let macs = [who.known_as, who.mac];
        let prefixes = macs.map(|mac| ["-", "/"].map(|sign| format!("{mac}{sign}")));
        for own in self.home.own_entities(PLATFORM) {
            let name = (own.domain().to_owned(), own.unique_id().to_owned());
            let mut prefixes = prefixes.iter().flatten();
            let is_ours = prefixes.any(|prefix| own.unique_id().starts_with(prefix));
            if is_ours && !unique.contains(&name) {
                unless_stopped(own.remove())?;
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
        let now = Instant::now();
        let begins = shown.lasts_until.max(now);
        // Each press counts for the rules, however fast they come.
        if begins > now + AHEAD && !key.is_event() {
            self.held.insert(key, begins - AHEAD);
            return Ok(());
        }
        shown.lasts_until = begins + EACH;
        self.held.remove(&key);
        self.show_one(key)
    }

    /// When to [`catch_up`](Self::catch_up).
    pub fn next_moment(&self) -> Option<Instant> {
        self.held.values().min().copied()
    }

    /// Show how those are that have waited until now.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn catch_up(&mut self) -> Result<(), Refused> {
        let now = Instant::now();
        let due = self.held.iter().filter(|(_, at)| **at <= now);
        let due: Vec<ThingKey> = due.map(|(key, _)| *key).collect();
        for key in due {
            self.held.remove(&key);
            if let Some(shown) = self.things.get_mut(&key) {
                shown.lasts_until += EACH;
            }
            self.show_one(key)?;
        }
        Ok(())
    }

    fn show_one(&self, key: ThingKey) -> Result<(), Refused> {
        self.things.get(&key).map_or(Ok(()), show)
    }

    /// The message for the device when the home asks `command` of `key`.
    pub fn message(
        &self,
        key: ThingKey,
        command: &Command,
    ) -> Result<(u32, Vec<u8>), ControlError> {
        let shown = self.things.get(&key).ok_or(ControlError::NotSupported)?;
        shown.thing.message(command)
    }

    /// The device has been told `command`. Only a button changes with that: it
    /// has no state of its own but when it was pressed last.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn told(&mut self, key: ThingKey, command: &Command) -> Result<(), Refused> {
        if *command != Command::Press {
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
        self.held.clear();
        for shown in self.things.values_mut() {
            shown.thing.state = None;
            if let Some((state, attributes)) = shown.thing.shown_without_the_device() {
                unless_stopped(shown.own.report(&state, attributes))?;
            } else {
                unless_stopped(shown.own.set_available(false))?;
            }
        }
        Ok(())
    }

    /// The device is asleep. Its things stay as they are, but for what says
    /// whether it is there.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn sleeps(&mut self) -> Result<(), Refused> {
        for (key, _) in std::mem::take(&mut self.held) {
            self.show_one(key)?;
        }
        for shown in self.things.values() {
            if let Some((state, attributes)) = shown.thing.shown_without_the_device() {
                unless_stopped(shown.own.report(&state, attributes))?;
            }
        }
        Ok(())
    }

    /// Nobody speaks for the device any more.
    pub fn leave(&self) {
        let things = self.things.values().map(|shown| &shown.own);
        for own in things.chain(self.others.values()) {
            // The home may have stopped before.
            let _ = own.set_available(false);
        }
    }

    fn note_alike(&mut self, host: &str) {
        if !std::mem::replace(&mut self.is_said_alike, true) {
            tracing::warn!(
                target: TARGET,
                "two things of the device at `{host}` have the same name, so your home shows only \
                 one of them; give them different names"
            );
        }
    }

    /// Whether `lock` is in the home: if somebody wants it, and if nobody has said
    /// anything and it was there before. The door that a rule locks in the evening
    /// would stay open otherwise. The log says what to write.
    fn shows_lock(&mut self, host: &str, lock: &NewEntity) -> bool {
        if let Some(is_wanted) = self.locks.are_wanted {
            return is_wanted;
        }
        let known = self.home.own_entities(PLATFORM);
        let is_old = known
            .iter()
            .any(|own| own.domain() == lock.domain && own.unique_id() == lock.unique_id);
        if is_old && !std::mem::replace(&mut self.locks.is_said_old, true) {
            tracing::warn!(
                target: TARGET,
                "the device at `{host}` has a lock that was in your home before, so it stays: \
                 locks with ESPHome have not been tried with a real one yet; write `locks: true` \
                 next to the address of the device if you want it, and `locks: false` if not"
            );
        }
        if !is_old && !std::mem::replace(&mut self.locks.is_said_new, true) {
            tracing::warn!(
                target: TARGET,
                "the device at `{host}` has a lock, and your home does not show it: locks with \
                 ESPHome have not been tried with a real one yet; if you want it all the same, \
                 write `locks: true` next to the address of the device"
            );
        }
        is_old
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

/// Tell the home how something is.
fn show(shown: &Shown) -> Result<(), Refused> {
    let (state, attributes) = shown.thing.shown();
    unless_stopped(shown.own.report(&state, attributes))
}

/// An error only if the home has stopped. Otherwise a person has removed the
/// entity, and it is back when the device is.
fn unless_stopped(told: Result<(), Refused>) -> Result<(), Refused> {
    match told {
        Err(stopped @ Refused::Stopped) => Err(stopped),
        _ => Ok(()),
    }
}

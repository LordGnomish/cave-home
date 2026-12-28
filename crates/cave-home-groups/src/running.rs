// SPDX-License-Identifier: Apache-2.0
//! The groups in a running home.
//!
//! A group is found out anew whenever one of its members changes, on the thread
//! and in the turn of that change: whoever hears of a member finds the group as
//! it is with it. No lock is held while the home is told something, because a
//! group can be a member of another one.

use crate::asks;
use crate::combine::old::{self, Old};
use crate::combine::{Before, Member, Mode, UNKNOWN, combined};
use crate::config::{Config, Kind, PLATFORM, Thing};
use crate::messages;
use crate::nested::{MOST, Nested};
use cave_home_automation::service::service_handler;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Event, HassError, Home, ListenerHandle,
    NewEntity, OwnEntity, Refused, State, SupportsResponse,
};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Weak};
use time::OffsetDateTime;

/// The services that make and change groups in the old form.
const SERVICES: [&str; 2] = ["set", "remove"];

/// The groups of a home, from their start to their stop.
#[derive(Debug)]
#[must_use = "groups that nobody holds have ended"]
pub struct Groups {
    running: Arc<Running>,
    /// Hears of every change as long as it is there.
    listener: Option<ListenerHandle>,
    /// The actions for messages that they offer. One that somebody else offers
    /// is not among them.
    messages: Vec<String>,
}

struct Running {
    home: Home,
    /// By their ids in the home.
    units: Mutex<BTreeMap<String, Arc<Unit>>>,
    /// The groups that each entity is in.
    watched: Mutex<HashMap<String, Vec<Arc<Unit>>>>,
    /// What the next group in the old form has for `order`.
    next: Mutex<usize>,
}

/// A group in the home.
struct Unit {
    id: String,
    entity: OwnEntity,
    thing: Mutex<Thing>,
    before: Mutex<Before>,
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("units", &self.units.lock().keys())
            .finish_non_exhaustive()
    }
}

impl Groups {
    /// Have the groups of `config` in `home`. Those of an earlier start that are
    /// not in it any more are removed.
    ///
    /// Rules that use them are added after this, so that they do not take the
    /// start for a change.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn start(config: Config, home: &Home) -> Result<Self, Refused> {
        let running = Arc::new(Running {
            home: home.clone(),
            units: Mutex::default(),
            watched: Mutex::default(),
            next: Mutex::default(),
        });
        let mut nested = Nested::default();
        for one in &config.messages {
            nested.add(one.id(), one.members());
        }
        let left_out = nested.left_out();
        let messages = config.messages.iter();
        let messages = messages.filter(|one| !left_out.contains(&one.id()));
        let messages = messages.filter(|one| (*one).clone().offer(home));
        let messages: Vec<String> = messages.map(|one| one.name.clone()).collect();
        let mut config = Some(config);
        let mut listener = None;
        running.in_turn(|| {
            if let Some(config) = config.take() {
                running.load(config);
            }
            let heard = Arc::downgrade(&running);
            listener = Some(home.bus().async_listen_dyn(
                "state_changed",
                Arc::new(move |event| {
                    if let Some(running) = heard.upgrade() {
                        running.hear(event);
                    }
                }),
            ));
        })?;
        for name in SERVICES {
            offer(&running, name);
        }
        Ok(Self {
            running,
            listener,
            messages,
        })
    }

    /// End them. They are not available then.
    pub fn stop(self) {
        for unit in self.running.all() {
            // A home that has stopped says so, and that is as good.
            let _ = unit.entity.set_available(false);
        }
    }
}

impl Drop for Groups {
    fn drop(&mut self) {
        self.listener = None;
        for name in SERVICES {
            self.running.home.services().remove(PLATFORM, name);
        }
        for name in &self.messages {
            messages::remove(&self.running.home, name);
        }
    }
}

impl Running {
    fn all(&self) -> Vec<Arc<Unit>> {
        self.units.lock().values().cloned().collect()
    }

    fn get(&self, id: &str) -> Option<Arc<Unit>> {
        self.units.lock().get(id).cloned()
    }

    /// Do `step` in its turn, unless the home has stopped.
    fn in_turn<T>(&self, mut step: impl FnMut() -> T) -> Result<T, Refused> {
        let mut done = None;
        self.home.bus().in_turn(&mut || done = Some(step()));
        done.ok_or(Refused::Stopped)
    }

    fn load(self: &Arc<Self>, config: Config) {
        let Config {
            things, not_read, ..
        } = config;
        for known in self.home.own_entities(PLATFORM) {
            let is_there = things
                .iter()
                .any(|thing| thing.domain == known.domain() && thing.key == known.unique_id());
            if !is_there && !not_read.contains(known.domain()) {
                // The only error is that it is gone.
                let _ = known.remove();
            }
        }
        for thing in things {
            self.add(thing);
        }
        self.leave_out();
        self.watch();
        // Those that are in others first, so that nobody sees a group before its
        // members are as they are.
        let mut told = BTreeSet::new();
        for unit in self.all() {
            self.tell_with_its_own(&unit, &mut told);
        }
    }

    /// Have `thing` as an entity of the home.
    fn add(self: &Arc<Self>, thing: Thing) -> Option<Arc<Unit>> {
        let is_asked = !matches!(
            thing.kind,
            Kind::Old(_) | Kind::Lock | Kind::Binary { .. } | Kind::Event | Kind::Sensor(_)
        );
        let id = Arc::new(Mutex::new(String::new()));
        let control = || -> Arc<dyn Control> {
            Arc::new(Asked {
                running: Arc::downgrade(self),
                id: id.clone(),
            })
        };
        let control = is_asked.then(control);
        let entity = |name: &str| NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: thing.key.clone(),
            domain: thing.domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        // A home makes the id of something new of its name; here it is made of
        // the one that stands in the file.
        let own = self.home.own_entities(PLATFORM);
        let is_known =
            |one: &OwnEntity| one.domain() == thing.domain && one.unique_id() == thing.key;
        let is_new = !own.iter().any(is_known);
        let added = if is_new {
            // A lamp in it can have the same name, and may come later.
            let first = entity(&thing.new_object_id());
            let first = self.home.add(first, control.clone());
            first.and_then(|_| self.home.add(entity(&thing.name), control))
        } else {
            self.home.add(entity(&thing.name), control)
        };
        let added = match added {
            Ok(added) => added,
            Err(error) => {
                tracing::error!(
                    target: "cave_home_groups",
                    "the group `{}` cannot be shown: {error} — start your home again, and update \
                     it if that does not help",
                    thing.name
                );
                return None;
            }
        };
        let own_id = added.id()?;
        id.lock().clone_from(&own_id);
        let unit = Arc::new(Unit {
            id: own_id.clone(),
            entity: added,
            thing: Mutex::new(thing),
            before: Mutex::default(),
        });
        self.units.lock().insert(own_id, unit.clone());
        Some(unit)
    }

    /// Find out anew whom to look at, and which words the groups in the old form
    /// have for on and off.
    fn watch(&self) {
        let units = self.all();
        let mut watched: HashMap<String, Vec<Arc<Unit>>> = HashMap::new();
        for unit in &units {
            let members = unit.thing.lock().members.clone();
            for id in members {
                let groups = watched.entry(id).or_default();
                if groups.iter().all(|one| one.id != unit.id) {
                    groups.push(unit.clone());
                }
            }
        }
        *self.watched.lock() = watched;
        for unit in &units {
            let mut pairs = BTreeSet::new();
            self.pairs(unit, &mut pairs, &mut BTreeSet::new());
            if let Kind::Old(old) = &mut unit.thing.lock().kind {
                old.words = pairs.first().copied().filter(|_| pairs.len() == 1);
            }
        }
        let orders = units
            .iter()
            .filter_map(|unit| match &unit.thing.lock().kind {
                Kind::Old(old) => Some(old.order + 1),
                _ => None,
            });
        let next = orders.max().unwrap_or_default();
        let mut own = self.next.lock();
        *own = next.max(*own);
    }

    /// The words of everything in `unit`, also through other groups.
    fn pairs(&self, unit: &Unit, pairs: &mut BTreeSet<old::Pair>, seen: &mut BTreeSet<String>) {
        if !seen.insert(unit.id.clone()) {
            return;
        }
        let members = unit.thing.lock().members.clone();
        for id in members {
            let domain = id.split_once('.').map_or("", |(domain, _)| domain);
            if let Some(pair) = old::pair(domain) {
                pairs.insert(pair);
            } else if let Some(unit) = self.get(&id) {
                self.pairs(&unit, pairs, seen);
            }
        }
    }

    fn tell_with_its_own(&self, unit: &Arc<Unit>, told: &mut BTreeSet<String>) {
        if !told.insert(unit.id.clone()) {
            return;
        }
        let members = unit.thing.lock().members.clone();
        for member in members.iter().filter_map(|id| self.get(id)) {
            self.tell_with_its_own(&member, told);
        }
        self.tell(unit, None);
    }

    /// Something has changed in the home.
    fn hear(&self, event: &Event) {
        let Some(id) = event.data.get("entity_id").and_then(Value::as_str) else {
            return;
        };
        let units = self.watched.lock().get(id).cloned();
        let Some(units) = units else { return };
        let old = event.data.get("old_state").and_then(Value::as_object);
        let old = old.and_then(|old| State::from_dict(old).ok());
        for unit in units {
            self.tell(&unit, Some((id, old.as_ref())));
        }
    }

    /// The members with `ids` and what they say. The home knows some of them from
    /// before, and they are as if they could not be reached.
    fn members(&self, ids: &[String]) -> Vec<Member> {
        let states = self.home.states();
        let ids = ids.iter();
        ids.map(|id| (id.clone(), states.get(id))).collect()
    }

    /// Tell the home what `unit` is. The turn is ours, and nobody hears of a state
    /// that is as it was.
    fn tell(&self, unit: &Unit, changed: Option<(&str, Option<&State>)>) {
        let (ids, kind, icon) = {
            let thing = unit.thing.lock();
            (
                thing.members.clone(),
                thing.kind.clone(),
                thing.icon.clone(),
            )
        };
        let members = self.members(&ids);
        let mut shown = combined(&kind, &ids, &members, changed, &mut unit.before.lock());
        if let Some(icon) = icon {
            shown.attributes.insert("icon".to_owned(), json!(icon));
        }
        let state = shown.state.as_deref().unwrap_or(UNKNOWN);
        let done = if shown.is_available {
            unit.entity.report(state, shown.attributes)
        } else {
            unit.entity.set_available(false)
        };
        if let Err(error) = done {
            tracing::error!(
                target: "cave_home_groups",
                "the group `{}` cannot be shown: {error} — start your home again, and update it \
                 if that does not help",
                unit.id
            );
        }
    }

    /// Everything in `unit` that is of its own kind and no group itself, each
    /// once.
    fn leaves(&self, unit: &Unit) -> Vec<String> {
        let mut leaves = Vec::new();
        let mut seen = BTreeSet::from([unit.id.clone()]);
        let mut next: Vec<String> = unit.thing.lock().members.clone();
        next.reverse();
        while let Some(id) = next.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            match self.get(&id) {
                Some(group) => next.extend(group.thing.lock().members.iter().rev().cloned()),
                None => leaves.push(id),
            }
        }
        leaves
    }

    /// Ask the members of the group `id` for `command`.
    async fn ask(&self, id: &str, command: Command) -> Result<(), ControlError> {
        let unit = self.get(id).ok_or(ControlError::NotSupported)?;
        if command == Command::Press {
            // The home believes that nobody has pressed them as long as they do not
            // say so, and this one is pressed here.
            let now = written(self.home.clock().now());
            unit.before.lock().last = Some((now, Attributes::new()));
            let told = self.in_turn(|| self.tell(&unit, None));
            told.map_err(|error| ControlError::Unreachable(error.to_string()))?;
        }
        let domain = unit.thing.lock().domain;
        let call = asks::call(command).ok_or(ControlError::NotSupported)?;
        let members = self.members(&self.leaves(&unit)).into_iter();
        // One that is not there is named all the same: the log says so.
        let meant = members.filter(|(_, state)| state.as_ref().is_none_or(|one| call.is_for(one)));
        let ids: Vec<String> = meant.map(|(id, _)| id).collect();
        if ids.is_empty() {
            return Ok(());
        }
        let mut data = call.data;
        data.insert("entity_id".to_owned(), json!(ids));
        let data = Some(Value::Object(data));
        let services = self.home.services().clone();
        let called = services.call(domain, call.service, data, None, false).await;
        called.map(drop).map_err(|error| {
            ControlError::Unsuitable(match error {
                HassError::ServiceValidationError(why) => why,
                other => other.to_string(),
            })
        })
    }

    /// What is in which group.
    fn nested(&self) -> Nested {
        let mut nested = Nested::default();
        for unit in self.all() {
            let members = unit.thing.lock().members.clone();
            nested.add(unit.id.clone(), members);
        }
        nested
    }

    /// Leave out the groups that are in themselves, and those that are too many in
    /// one another. The file has shown most of them already, but an id can be
    /// another one in the home.
    fn leave_out(&self) {
        for id in self.nested().left_out() {
            let unit = self.units.lock().remove(&id);
            if let Some(unit) = unit {
                let _ = unit.entity.set_available(false);
            }
        }
    }

    /// `group.set`: make a group, or change one.
    fn set(self: &Arc<Self>, wanted: &Set) -> Result<(), String> {
        let id = format!("{PLATFORM}.{}", wanted.object_id);
        let known = self.get(&id);
        let members = match (&wanted.members, &known) {
            (Some(Members::These(ids)), _) | (Some(Members::And(ids)), None) => ids.clone(),
            (Some(Members::And(more)), Some(unit)) => {
                let mut ids = unit.thing.lock().members.clone();
                ids.extend(more.iter().cloned());
                let mut seen = BTreeSet::new();
                ids.retain(|id| seen.insert(id.clone()));
                ids
            }
            (Some(Members::Without(less)), Some(unit)) => {
                let mut ids = unit.thing.lock().members.clone();
                ids.retain(|id| !less.contains(id));
                ids
            }
            (_, Some(unit)) => unit.thing.lock().members.clone(),
            (_, None) => Vec::new(),
        };
        let mut nested = self.nested();
        nested.set(&id, members.clone());
        if nested.is_in_itself(&id) {
            return Err(format!("`{id}` cannot be in itself"));
        }
        if !nested.first_too_many().is_empty() {
            return Err(format!(
                "`{id}` cannot be one of more than {MOST} groups in one another"
            ));
        }
        let unit = if let Some(unit) = known {
            self.change(&unit, wanted, members)?;
            unit
        } else {
            let object_id = wanted.object_id.clone();
            let name = wanted.name.clone();
            let old = Old {
                mode: wanted.mode.unwrap_or(Mode::Any),
                words: None,
                order: *self.next.lock(),
                is_made: true,
            };
            let thing = Thing {
                domain: PLATFORM,
                key: object_id.clone(),
                name: name.unwrap_or_else(|| object_id.clone()),
                object_id,
                icon: wanted.icon.clone(),
                members,
                kind: Kind::Old(old),
            };
            self.add(thing).ok_or("could not make the group")?
        };
        self.watch();
        self.tell(&unit, None);
        Ok(())
    }

    /// `unit` has these `members` from now on, and what else is `wanted`.
    fn change(&self, unit: &Unit, wanted: &Set, members: Vec<String>) -> Result<(), String> {
        {
            let mut thing = unit.thing.lock();
            thing.members = members;
            thing.icon = wanted.icon.clone().or_else(|| thing.icon.take());
            if let (Kind::Old(old), Some(mode)) = (&mut thing.kind, wanted.mode) {
                old.mode = mode;
            }
        }
        let Some(name) = &wanted.name else {
            return Ok(());
        };
        unit.thing.lock().name.clone_from(name);
        let entity = NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: unit.entity.unique_id().to_owned(),
            domain: PLATFORM.to_owned(),
            name: name.clone(),
            device: None,
        };
        let named = self.home.add(entity, None);
        named.map(drop).map_err(|error| error.to_string())
    }

    /// `group.remove`
    fn remove(&self, object_id: &str) {
        let id = format!("{PLATFORM}.{object_id}");
        let unit = self.units.lock().remove(&id);
        let Some(unit) = unit else {
            tracing::warn!(target: "cave_home_groups", "there is no group `{id}` to remove");
            return;
        };
        self.watch();
        // The only error is that it is gone.
        let _ = unit.entity.remove();
    }
}

/// `moment` as Home Assistant writes the time of a press.
fn written(moment: OffsetDateTime) -> String {
    let moment = moment.to_offset(time::UtcOffset::UTC);
    let (date, time) = (moment.date(), moment.time());
    let (hour, minute, second, micro) = time.as_hms_micro();
    format!("{date}T{hour:02}:{minute:02}:{second:02}.{micro:06}+00:00")
}

/// The way from the home to the members of a group.
struct Asked {
    running: Weak<Running>,
    id: Arc<Mutex<String>>,
}

impl Control for Asked {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let (running, id) = (self.running.clone(), self.id.lock().clone());
        Box::pin(async move {
            let running = running.upgrade();
            let running = running.ok_or(ControlError::NotSupported)?;
            running.ask(&id, command).await
        })
    }
}

/// What `group.set` is told.
struct Set {
    object_id: String,
    name: Option<String>,
    icon: Option<String>,
    mode: Option<Mode>,
    members: Option<Members>,
}

enum Members {
    These(Vec<String>),
    And(Vec<String>),
    Without(Vec<String>),
}

type Change = fn(Vec<String>) -> Members;

const CHANGES: [(&str, Change); 3] = [
    ("entities", Members::These),
    ("add_entities", Members::And),
    ("remove_entities", Members::Without),
];

fn object_id(fields: &Map<String, Value>) -> Result<String, String> {
    let given = fields.get("object_id").and_then(Value::as_str);
    let given = given.ok_or("needs an `object_id`, the id without `group.`")?;
    let is_right = cave_home_core::util::slugify(given) == given && !given.is_empty();
    is_right
        .then(|| given.to_owned())
        .ok_or_else(|| format!("does not take `{given}` for `object_id`"))
}

fn known(fields: &Map<String, Value>, names: &[&str]) -> Result<(), String> {
    let slip = fields.keys().find(|name| !names.contains(&name.as_str()));
    slip.map_or(Ok(()), |name| Err(format!("does not take `{name}`")))
}

impl Set {
    fn read(fields: &Map<String, Value>) -> Result<Self, String> {
        known(
            fields,
            &[
                "object_id",
                "name",
                "icon",
                "all",
                "entities",
                "add_entities",
                "remove_entities",
            ],
        )?;
        let text = |name: &str| match fields.get(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("needs a text for `{name}`")),
        };
        let mode = match fields.get("all") {
            None => None,
            Some(Value::Bool(true)) => Some(Mode::All),
            Some(Value::Bool(false)) => Some(Mode::Any),
            Some(_) => return Err("needs `true` or `false` for `all`".to_owned()),
        };
        let mut changes = CHANGES.iter().filter_map(|(name, change)| {
            let given = fields.get(*name)?;
            Some(
                ids(given)
                    .map(change)
                    .ok_or_else(|| format!("needs entities for `{name}`, such as `light.hall`")),
            )
        });
        let members = changes.next().transpose()?;
        if changes.next().is_some() {
            return Err("takes one of `entities`, `add_entities` and `remove_entities`".to_owned());
        }
        Ok(Self {
            object_id: object_id(fields)?,
            name: text("name")?,
            icon: text("icon")?,
            mode,
            members,
        })
    }
}

/// The ids in `given`: a list, or a text with commas.
fn ids(given: &Value) -> Option<Vec<String>> {
    let words: Vec<&str> = match given {
        Value::Null => Vec::new(),
        Value::String(text) => text.split(',').collect(),
        Value::Array(list) => list.iter().map(Value::as_str).collect::<Option<_>>()?,
        _ => return None,
    };
    let ids: Vec<String> = words
        .iter()
        .map(|word| word.trim().to_lowercase())
        .collect();
    let is_id = |id: &String| cave_home_automation::state::valid_entity_id(id);
    ids.iter().all(is_id).then_some(ids)
}

/// Offer `group.set` or `group.remove`.
fn offer(running: &Arc<Running>, name: &'static str) {
    let invalid =
        move |why: String| HassError::ServiceValidationError(format!("{PLATFORM}.{name} {why}"));
    let fields = |data: &Value| match data {
        Value::Object(fields) => Ok(fields.clone()),
        Value::Null => Ok(Map::new()),
        _ => Err("takes names with values".to_owned()),
    };
    let check = move |data: &Value| {
        let checked = fields(data).and_then(|fields| match name {
            "set" => Set::read(&fields).map(drop),
            _ => known(&fields, &["object_id"]).and_then(|()| object_id(&fields).map(drop)),
        });
        checked.map(|()| data.clone()).map_err(invalid)
    };
    let weak = Arc::downgrade(running);
    let handler = service_handler(move |call| {
        let running = weak.upgrade();
        async move {
            let running = running.ok_or_else(|| HassError::msg(Refused::Stopped))?;
            let fields = fields(&call.data).map_err(invalid)?;
            let done = if name == "set" {
                let wanted = Set::read(&fields).map_err(invalid)?;
                running.in_turn(|| running.set(&wanted))
            } else {
                let id = object_id(&fields).map_err(invalid)?;
                running.in_turn(|| {
                    running.remove(&id);
                    Ok(())
                })
            };
            done.map_err(HassError::msg)?.map_err(invalid)?;
            Ok(None)
        }
    });
    let services = running.home.services();
    let check = Arc::new(check);
    services.register(PLATFORM, name, handler, Some(check), SupportsResponse::None);
}

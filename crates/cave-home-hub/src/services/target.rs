// SPDX-License-Identifier: Apache-2.0
//! Whom a call is for.
//!
//! As `helpers/target.py` and `helpers/service.py` of Home Assistant have it:
//! entities by their ids, all that are in a room, all of a device, each of them
//! one or several, and all of that together. What stands in `exclude` in the same
//! way is left out, however the call has found it.
//!
//! A room has the entities that are placed in it and those of its devices that
//! have no room of their own. What only sets a device up
//! ([`Home::add_setting`](crate::Home::add_setting)) is not among them, but who
//! leaves out a room leaves it out as well.

use crate::home::Inner;
use crate::known::Known;
use cave_home_automation::state::valid_entity_id;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const ENTITY_ID: &str = "entity_id";
const AREA_ID: &str = "area_id";
const DEVICE_ID: &str = "device_id";
const EXCLUDE: &str = "exclude";

/// What a call can be for, and what it leaves out. The home has nothing yet that
/// `floor_id` and `label_id` could mean.
pub const TARGETS: [&str; 6] = [
    ENTITY_ID, AREA_ID, DEVICE_ID, "floor_id", "label_id", EXCLUDE,
];

/// `entity_id` for every entity of the domain.
const ALL: &str = "all";
/// For nobody.
const NONE: &str = "none";

/// Whom a call is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// `None` for every entity of the domain.
    these: Option<Things>,
    /// Who is left out.
    but: Things,
}

/// Entities, rooms and devices, by their ids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Things {
    entities: Vec<String>,
    rooms: Vec<String>,
    devices: Vec<String>,
}

/// The entities a call is for, by id. The value says whether the call names
/// the entity itself.
pub type Named = BTreeMap<String, bool>;

/// Whom a target stands for in a home.
pub struct Found {
    /// The entities, of whatever domain.
    pub entities: Named,
    /// Those of them that the target leaves out.
    pub left_out: Vec<String>,
    /// The target without the rooms and devices that the home does not have.
    pub known: Target,
    /// Those, as a person reads it.
    pub missing: Vec<String>,
    /// What the target is to leave out and the home does not have, as a person
    /// reads it.
    not_left_out: Vec<String>,
    /// The rooms that it calls by their names, each with its id. They are not
    /// taken for the rooms: a name is another one as soon as somebody changes
    /// it, and a call goes by what stays, as in Home Assistant.
    pub by_name: Vec<(String, String)>,
}

impl Found {
    /// Whether there is all that the target names.
    pub fn is_whole(&self) -> bool {
        self.missing.is_empty() && self.by_name.is_empty()
    }

    /// The rooms and devices, or `all`, as a person reads it. It is empty for a
    /// call that names entities alone, or nobody.
    pub fn places(&self) -> String {
        let Some(Things { rooms, devices, .. }) = &self.known.these else {
            return format!("`{ALL}`");
        };
        let rooms = rooms.iter().map(|id| a_room(id));
        rooms
            .chain(devices.iter().map(|id| a_device(id)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Have the log say what a call names in vain. `call` says which one it is.
    pub fn say(&self, call: impl Fn() -> String) {
        for (name, id) in &self.by_name {
            tracing::warn!(
                target: "cave_home_hub",
                "{}: write `{id}` for the room `{name}` — that stays when the room gets another \
                 name",
                call()
            );
        }
        if !self.missing.is_empty() {
            tracing::warn!(
                target: "cave_home_hub",
                "{}: your home cannot reach {} — check how it is written, and that it has power",
                call(),
                self.missing.join(", ")
            );
        }
        // More of the home is asked than somebody wants.
        if !self.not_left_out.is_empty() {
            tracing::warn!(
                target: "cave_home_hub",
                "{} is to leave out {}: your home does not have that",
                call(),
                self.not_left_out.join(", ")
            );
        }
    }
}

impl Target {
    /// The target in `fields`, `None` if there is none.
    ///
    /// # Errors
    /// It is no target, or one this home does not know.
    pub fn read(fields: &Map<String, Value>) -> Result<Option<Self>, String> {
        let entities = fields.get(ENTITY_ID);
        let is_for_all = entities.is_some_and(|given| is_word(given, ALL));
        let entities = entities.filter(|_| !is_for_all);
        let these = Things::read(fields, entities, "be for")?;
        let but = match fields.get(EXCLUDE) {
            None => Things::default(),
            Some(Value::Object(but)) => {
                let is_known = |name: &str| name != EXCLUDE && TARGETS.contains(&name);
                if let Some(name) = but.keys().find(|name| !is_known(name)) {
                    return Err(format!("does not take `{name}` in `{EXCLUDE}`"));
                }
                Things::read(but, but.get(ENTITY_ID), "leave out")?.unwrap_or_default()
            }
            Some(_) => {
                return Err(format!(
                    "takes an `{ENTITY_ID}`, an `{AREA_ID}` or a `{DEVICE_ID}` in `{EXCLUDE}`"
                ));
            }
        };
        let these = if is_for_all {
            Some(None)
        } else {
            these.map(Some)
        };
        Ok(these.map(|these| Self { these, but }))
    }

    /// Whether it is for every entity of the domain.
    pub const fn is_all(&self) -> bool {
        self.these.is_none()
    }

    /// Write it into `fields` in the one form that [`read`](Self::read) needs
    /// not look at twice: lists of what is there.
    pub fn write(&self, fields: &mut Map<String, Value>) {
        for name in TARGETS {
            fields.remove(name);
        }
        match &self.these {
            None => {
                fields.insert(ENTITY_ID.to_owned(), json!(ALL));
            }
            Some(these) => {
                these.write(fields);
                if these.is_empty() {
                    fields.insert(ENTITY_ID.to_owned(), json!([]));
                }
            }
        }
        if !self.but.is_empty() {
            let mut but = Map::new();
            self.but.write(&mut but);
            fields.insert(EXCLUDE.to_owned(), but.into());
        }
    }

    /// Whom it stands for in `home`.
    pub fn found(&self, home: &Inner) -> Found {
        let everything = self.these.is_none().then(|| home.everything());
        let mut entities = everything.unwrap_or_default();
        let named = self.these.as_ref();
        let named = named.map(|these| home.without_groups(&these.entities));
        let known = home.known.read();
        let mut lost = Lost::default();
        let these = self.these.as_ref().map(|these| {
            let there = these.in_places(&known, false).into_iter();
            entities.extend(there.map(|id| (id, false)));
            these.known(&known, &mut lost)
        });
        entities.extend(named.into_iter().flatten().map(|id| (id, true)));
        let Lost {
            what: missing,
            mut by_name,
        } = lost;

        let mut lost = Lost::default();
        let mut but = self.but.known(&known, &mut lost);
        let is_gone = |id: &&String| known.entities.get(id).is_none();
        lost.what
            .extend(but.entities.iter().filter(is_gone).cloned());
        but.entities.retain(|id| !is_gone(&id));
        by_name.append(&mut lost.by_name);
        let mut others = but.in_places(&known, true);
        drop(known);
        others.extend(but.entities.iter().cloned());
        home.each_once(&mut entities);
        let others = home.with_members(others);
        home.take_apart(&mut entities, &others);
        let others = others.into_iter();
        let left_out = others.filter(|id| entities.remove(id).is_some());
        let left_out = left_out.collect();
        Found {
            entities,
            left_out,
            known: Self { these, but },
            missing,
            not_left_out: lost.what,
            by_name,
        }
    }
}

/// What a call names and the home does not have: as a person reads it, and the
/// rooms that it calls by their names, each with its id.
#[derive(Default)]
struct Lost {
    what: Vec<String>,
    by_name: Vec<(String, String)>,
}

impl Things {
    /// These `entities`, and the rooms and devices in `fields`. `None` if there is
    /// nothing about any of them. `does` is what the call cannot do with one that
    /// it does not understand.
    fn read(
        fields: &Map<String, Value>,
        entities: Option<&Value>,
        does: &str,
    ) -> Result<Option<Self>, String> {
        for (name, what) in [("floor_id", "floors"), ("label_id", "labels")] {
            if fields.contains_key(name) {
                return Err(format!(
                    "cannot {does} a `{name}`: your home has no {what} yet"
                ));
            }
        }
        let entities = match entities {
            Some(given) if is_word(given, NONE) => Some(Vec::new()),
            Some(given) => Some(entity_ids(given, does)?),
            None => None,
        };
        let rooms = names(fields, AREA_ID)?;
        let devices = names(fields, DEVICE_ID)?;
        if entities.is_none() && rooms.is_none() && devices.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            entities: entities.unwrap_or_default(),
            rooms: rooms.unwrap_or_default(),
            devices: devices.unwrap_or_default(),
        }))
    }

    /// Write into `fields` what is there.
    fn write(&self, fields: &mut Map<String, Value>) {
        for (name, ids) in [
            (ENTITY_ID, &self.entities),
            (AREA_ID, &self.rooms),
            (DEVICE_ID, &self.devices),
        ] {
            if !ids.is_empty() {
                fields.insert(name.to_owned(), json!(ids));
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.entities.is_empty() && self.rooms.is_empty() && self.devices.is_empty()
    }

    /// The entities that are in its rooms or belong to its devices, and those that
    /// set up what is there if there shall be `settings` (`_include_entry`).
    fn in_places(&self, known: &Known, settings: bool) -> BTreeSet<String> {
        if self.rooms.is_empty() && self.devices.is_empty() {
            return BTreeSet::new();
        }
        let is_meant = |ids: &[String], id: Option<&String>| id.is_some_and(|id| ids.contains(id));
        let entities = known.entities.list().into_iter();
        let entities = entities.filter(|entity| settings || entity.entity_category.is_none());
        let there = entities.filter(|entity| {
            let room = known.area_of(&entity.entity_id).map(|room| room.id);
            is_meant(&self.rooms, room.as_ref())
                || is_meant(&self.devices, entity.device_id.as_ref())
        });
        there.map(|entity| entity.entity_id).collect()
    }

    /// It without the rooms and devices that the home does not have, which are
    /// `lost`.
    fn known(&self, known: &Known, lost: &mut Lost) -> Self {
        let (rooms, no_rooms): (Vec<_>, Vec<_>) = self
            .rooms
            .iter()
            .cloned()
            .partition(|id| known.areas.get(id).is_some());
        let (devices, no_devices): (Vec<_>, Vec<_>) = self
            .devices
            .iter()
            .cloned()
            .partition(|id| known.devices.get(id).is_some());
        for room in no_rooms {
            match known.areas.get_by_name(&room) {
                Some(called) => lost.by_name.push((room, called.id)),
                None => lost.what.push(a_room(&room)),
            }
        }
        lost.what.extend(no_devices.iter().map(|id| a_device(id)));
        Self {
            entities: self.entities.clone(),
            rooms,
            devices,
        }
    }
}

/// Whoever adds an entity that stands for several others
/// (`components/group/`), with their ids in its attribute `entity_id`.
const GROUP: &str = "group";

/// Whether a group with this id can be asked itself. One of anything cannot, and
/// neither can one of locks.
fn can_be_asked(id: &str) -> bool {
    !(id.starts_with("group.") || id.starts_with("lock."))
}

impl Inner {
    /// What the group `id` has in it, `None` if it is none.
    fn in_group(&self, id: &str) -> Option<Vec<String>> {
        let known = self.known.read().entities.get(id)?;
        if known.platform != GROUP {
            return None;
        }
        let state = self.states.get(id)?;
        let members = state.attributes.get(ENTITY_ID)?.as_array()?.iter();
        Some(
            members
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        )
    }

    /// `ids` with what is in a group in the place of the group, each once, for
    /// those groups that cannot be asked themselves (`expand_entity_ids`,
    /// `helpers/group.py`).
    fn without_groups(&self, ids: &[String]) -> BTreeSet<String> {
        let (mut found, mut seen) = (BTreeSet::new(), BTreeSet::new());
        let mut next = ids.to_vec();
        while let Some(id) = next.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            match self.in_group(&id).filter(|_| !can_be_asked(&id)) {
                Some(members) => next.extend(members),
                None => {
                    found.insert(id);
                }
            }
        }
        found
    }

    /// Leave out the groups in `found` that nobody has named and whose members are
    /// all in there: a lamp that hangs in a room with its group would be asked
    /// twice, and a toggle would do nothing.
    fn each_once(&self, found: &mut Named) {
        let groups: Vec<String> = found
            .iter()
            .filter(|(id, is_named)| {
                let members = (!**is_named).then(|| self.in_group(id)).flatten();
                members.is_some_and(|members| members.iter().all(|id| found.contains_key(id)))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in groups {
            found.remove(&id);
        }
    }

    /// `ids` with all there is in the groups among them, also in those that are in
    /// another one.
    fn with_members(&self, ids: BTreeSet<String>) -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        let mut next: Vec<String> = ids.into_iter().collect();
        while let Some(id) = next.pop() {
            if all.insert(id.clone()) {
                next.extend(self.in_group(&id).unwrap_or_default());
            }
        }
        all
    }

    /// Have those in a group asked by themselves if one of them is among those that
    /// are `left_out`: the group would ask that one as well. In Home Assistant it
    /// does.
    fn take_apart(&self, found: &mut Named, left_out: &BTreeSet<String>) {
        let mut next: Vec<(String, bool)> = found.clone().into_iter().collect();
        let mut seen = BTreeSet::new();
        while let Some((id, is_named)) = next.pop() {
            if left_out.contains(&id) || !seen.insert(id.clone()) {
                continue;
            }
            let members = self.in_group(&id).filter(|_| can_be_asked(&id));
            let members = members.unwrap_or_default();
            let all = self.with_members(members.iter().cloned().collect());
            if all.is_disjoint(left_out) {
                *found.entry(id).or_default() |= is_named;
            } else {
                found.remove(&id);
                next.extend(members.into_iter().map(|id| (id, is_named)));
            }
        }
    }
}

fn a_room(id: &str) -> String {
    format!("the room `{id}`")
}

fn a_device(id: &str) -> String {
    format!("the device `{id}`")
}

/// Whether `given` is `word`, in large or small letters.
fn is_word(given: &Value, word: &str) -> bool {
    given
        .as_str()
        .is_some_and(|given| given.eq_ignore_ascii_case(word))
}

/// The entity ids in `given`, each of them once. `does` is what the call cannot do
/// with one that is none.
pub fn entity_ids(given: &Value, does: &str) -> Result<Vec<String>, String> {
    let no_entity_id = |value: &Value| format!("cannot {does} {value}, which is no entity id");
    let named: Vec<&str> = match given {
        Value::String(text) => text.split(',').map(str::trim).collect(),
        Value::Array(list) => list
            .iter()
            .map(|id| id.as_str().ok_or_else(|| no_entity_id(id)))
            .collect::<Result<_, _>>()?,
        other => return Err(no_entity_id(other)),
    };
    let mut ids = Vec::new();
    for id in named {
        let id = id.to_lowercase();
        if !valid_entity_id(&id) {
            return Err(no_entity_id(&json!(id)));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The ids of rooms or devices in the field `name`: one or a list.
fn names(fields: &Map<String, Value>, name: &str) -> Result<Option<Vec<String>>, String> {
    let given = match fields.get(name) {
        None => return Ok(None),
        Some(Value::Null) => return Ok(Some(Vec::new())),
        Some(given) if is_word(given, NONE) => return Ok(Some(Vec::new())),
        Some(Value::Array(list)) => list.as_slice(),
        Some(one) => std::slice::from_ref(one),
    };
    let ids: Option<BTreeSet<&str>> = given.iter().map(Value::as_str).collect();
    let ids = ids.ok_or_else(|| format!("takes an id or a list of ids for `{name}`"))?;
    Ok(Some(ids.into_iter().map(str::to_owned).collect()))
}

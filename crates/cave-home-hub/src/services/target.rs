// SPDX-License-Identifier: Apache-2.0
//! Whom a call is for.
//!
//! As `helpers/target.py` and `helpers/service.py` of Home Assistant, release
//! 2026.5.2, have it: entities by their ids, all that are in a room, all of a
//! device, each of them one or several, and all of that together.
//!
//! A room has the entities that are placed in it and those of its devices that
//! have no room of their own. What only sets a device up
//! ([`Home::add_setting`](crate::Home::add_setting)) is not among them.

use crate::home::Inner;
use cave_home_automation::state::valid_entity_id;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const ENTITY_ID: &str = "entity_id";
const AREA_ID: &str = "area_id";
const DEVICE_ID: &str = "device_id";

/// What a call can be for. The home has nothing yet that the last two could
/// mean.
pub const TARGETS: [&str; 5] = [ENTITY_ID, AREA_ID, DEVICE_ID, "floor_id", "label_id"];

/// `entity_id` for every entity of the domain.
const ALL: &str = "all";
/// For nobody.
const NONE: &str = "none";

/// Whom a call is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Every entity of the domain.
    All,
    /// These, those in these rooms and those of these devices.
    These {
        entities: Vec<String>,
        rooms: Vec<String>,
        devices: Vec<String>,
    },
}

/// The entities a call is for, by id. The value says whether the call names
/// the entity itself.
pub type Named = BTreeMap<String, bool>;

/// Whom a target stands for in a home.
pub struct Found {
    /// The entities, of whatever domain. `None` for all of them.
    pub entities: Option<Named>,
    /// The target without the rooms and devices that the home does not have.
    pub known: Target,
    /// Those, as a person reads it.
    pub missing: Vec<String>,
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
        let Target::These { rooms, devices, .. } = &self.known else {
            return format!("`{ALL}`");
        };
        let rooms = rooms.iter().map(|id| format!("the room `{id}`"));
        let devices = devices.iter().map(|id| format!("the device `{id}`"));
        rooms.chain(devices).collect::<Vec<_>>().join(", ")
    }

    /// Have the log say what a call of `domain.service` names in vain.
    pub fn say(&self, domain: &str, service: &str) {
        for (name, id) in &self.by_name {
            tracing::warn!(
                target: "cave_home_hub",
                "{domain}.{service}: the room `{name}` is `{id}` in a call"
            );
        }
        if !self.missing.is_empty() {
            tracing::warn!(
                target: "cave_home_hub",
                "{domain}.{service}: {} missing or not available",
                self.missing.join(", ")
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
        for (name, what) in [("floor_id", "floors"), ("label_id", "labels")] {
            if fields.contains_key(name) {
                return Err(format!(
                    "cannot be for a `{name}`: your home has no {what} yet"
                ));
            }
        }
        let entities = match fields.get(ENTITY_ID) {
            Some(given) if is_word(given, ALL) => return Ok(Some(Self::All)),
            Some(given) if is_word(given, NONE) => Some(Vec::new()),
            Some(given) => Some(entity_ids(given)?),
            None => None,
        };
        let rooms = names(fields, AREA_ID)?;
        let devices = names(fields, DEVICE_ID)?;
        if entities.is_none() && rooms.is_none() && devices.is_none() {
            return Ok(None);
        }
        Ok(Some(Self::These {
            entities: entities.unwrap_or_default(),
            rooms: rooms.unwrap_or_default(),
            devices: devices.unwrap_or_default(),
        }))
    }

    /// Write it into `fields` in the one form that [`read`](Self::read) needs
    /// not look at twice: lists of what is there.
    pub fn write(&self, fields: &mut Map<String, Value>) {
        for name in TARGETS {
            fields.remove(name);
        }
        match self {
            Self::All => {
                fields.insert(ENTITY_ID.to_owned(), json!(ALL));
            }
            Self::These {
                entities,
                rooms,
                devices,
            } => {
                for (name, ids) in [(AREA_ID, rooms), (DEVICE_ID, devices)] {
                    if !ids.is_empty() {
                        fields.insert(name.to_owned(), json!(ids));
                    }
                }
                if !entities.is_empty() || (rooms.is_empty() && devices.is_empty()) {
                    fields.insert(ENTITY_ID.to_owned(), json!(entities));
                }
            }
        }
    }

    /// Whom it stands for in `home`.
    pub fn found(&self, home: &Inner) -> Found {
        let Self::These {
            entities,
            rooms,
            devices,
        } = self
        else {
            return Found {
                entities: None,
                known: Self::All,
                missing: Vec::new(),
                by_name: Vec::new(),
            };
        };
        let known = home.known.read();
        let mut found = Named::new();
        if !(rooms.is_empty() && devices.is_empty()) {
            let is_meant =
                |ids: &[String], id: Option<&String>| id.is_some_and(|id| ids.contains(id));
            // A setting is asked when it is named (`_include_entry`).
            let used = known.entities.list().into_iter();
            for entity in used.filter(|entity| entity.entity_category.is_none()) {
                let room = known.area_of(&entity.entity_id).map(|room| room.id);
                let device = entity.device_id.as_ref();
                if is_meant(rooms, room.as_ref()) || is_meant(devices, device) {
                    found.insert(entity.entity_id, false);
                }
            }
        }
        drop(known);
        found.extend(
            home.without_groups(entities)
                .into_iter()
                .map(|id| (id, true)),
        );
        let known = home.known.read();
        let rooms = rooms.iter().cloned();
        let (rooms, no_rooms): (Vec<_>, Vec<_>) =
            rooms.partition(|id| known.areas.get(id).is_some());
        let devices = devices.iter().cloned();
        let (devices, no_devices): (Vec<_>, Vec<_>) =
            devices.partition(|id| known.devices.get(id).is_some());
        let (mut missing, mut by_name) = (Vec::new(), Vec::new());
        for room in no_rooms {
            match known.areas.get_by_name(&room) {
                Some(called) => by_name.push((room, called.id)),
                None => missing.push(format!("the room `{room}`")),
            }
        }
        missing.extend(no_devices.iter().map(|id| format!("the device `{id}`")));
        drop(known);
        Found {
            entities: Some(found),
            known: Self::These {
                entities: entities.clone(),
                rooms,
                devices,
            },
            missing,
            by_name,
        }
    }
}

/// Whoever adds an entity that stands for several others
/// (`components/group/`), with their ids in its attribute `entity_id`.
const GROUP: &str = "group";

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
    /// those groups that cannot be asked themselves: the ones of anything, and
    /// those of locks (`expand_entity_ids`, `helpers/group.py`).
    fn without_groups(&self, ids: &[String]) -> BTreeSet<String> {
        let (mut found, mut seen) = (BTreeSet::new(), BTreeSet::new());
        let mut next = ids.to_vec();
        while let Some(id) = next.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let is_open = id.starts_with("group.") || id.starts_with("lock.");
            match self.in_group(&id).filter(|_| is_open) {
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
    pub fn each_once(&self, found: &mut Named) {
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
}

/// Whether `given` is `word`, in large or small letters.
fn is_word(given: &Value, word: &str) -> bool {
    given
        .as_str()
        .is_some_and(|given| given.eq_ignore_ascii_case(word))
}

/// The entity ids in `given`, each of them once.
pub fn entity_ids(given: &Value) -> Result<Vec<String>, String> {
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

fn no_entity_id(value: &Value) -> String {
    format!("cannot be for {value}, which is no entity id")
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

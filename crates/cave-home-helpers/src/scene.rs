// SPDX-License-Identifier: Apache-2.0
//! `scene`: how several things in the home should be at the same time
//! (`components/homeassistant/scene.py` and `components/scene/__init__.py`,
//! release 2026.5.2).
//!
//! The state of a scene is when it was turned on last.

use crate::config::Thing;
use crate::kinds::{
    Act, Data, Done, Form, Helper, Kind, Saved, Settings as Any, UNKNOWN, given, needed, only,
    service,
};
use crate::problem::{Findings, cut};
use crate::reach::{self, Shown};
use crate::reader::{Block, has_tag};
use crate::value;
use crate::when::{Now, iso};
use crate::yaml::{Node, Value as Yaml};
use cave_home_automation::state::valid_entity_id;
use cave_home_core::util::slugify;
use cave_home_hub::Attributes;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const DOMAIN: &str = "scene";

pub const KIND: Kind = Kind {
    domain: DOMAIN,
    form: Form::Own(read),
    services: &[service!("turn_on", ["transition"], |data| {
        Ok(transition(data)?
            .map(|transition| crate::kinds::data([("transition", json!(transition))]))
            .unwrap_or_default())
    })],
};

/// How the entities should be, by their ids.
pub type Wanted = BTreeMap<String, Shown>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The `id` in the file. A scene that a service has made has none.
    pub id: Option<String>,
    pub wanted: Wanted,
}

/// The seconds a scene takes, from 0 to 6553.
fn transition(data: &Data) -> Result<Option<f64>, String> {
    let seconds = given(data, "transition", "a number of seconds", value::number)?;
    Ok(seconds.map(|seconds| seconds.clamp(0.0, 6553.0)))
}

/// The scenes in `node`, a list, each with its line.
fn read(node: &Node, found: &mut Findings) -> Vec<(usize, Thing)> {
    let items = match &node.value {
        Yaml::List(items) => items.as_slice(),
        _ => std::slice::from_ref(node),
    };
    let mut scenes = Vec::new();
    for item in items {
        found.part = name_of(item).map(|name| format!("scene \"{}\"", cut(name)));
        if let Some(thing) = read_scene(item, found) {
            scenes.push((item.line, thing));
        }
        found.part = None;
    }
    scenes
}

fn name_of(node: &Node) -> Option<&str> {
    match &node.field("name")?.value {
        Yaml::Text { text, .. } => Some(text),
        _ => None,
    }
}

fn read_scene(node: &Node, found: &mut Findings) -> Option<Thing> {
    let before = found.problems.len();
    let known = ["id", "name", "icon", "entities", "metadata"];
    let block = Block::of(node, "a scene", &known, found)?;
    block.needs("name", found);
    block.needs("entities", found);
    let (name, icon) = (block.text("name", found), block.icon(found));
    // Home Assistant writes a number without quotes for it itself.
    let id = block.read("id", "a text", found, value::text);
    let mut wanted = Wanted::new();
    if let Some((line, entities)) = block.get("entities") {
        match &entities.value {
            Yaml::Fields(entities) => {
                for entity in entities {
                    let id = entity.name.to_lowercase();
                    if !valid_entity_id(&id) {
                        let what = format!("`{}` is not the id of an entity", cut(&id));
                        found.tell(entity.line, what);
                    } else if let Some(shown) = read_state(&entity.value, &id, found) {
                        if wanted.contains_key(&id) {
                            found.tell(entity.line, format!("`{id}` is in this scene already"));
                        }
                        wanted.insert(id, shown);
                    }
                }
            }
            Yaml::Nothing => {}
            _ => found.tell(line, "`entities` has ids of entities, each with its state"),
        }
    }
    if found.problems.len() > before {
        return None;
    }
    let name = name?;
    Some(Thing {
        domain: DOMAIN,
        object_id: match slugify(&name) {
            // A name without a letter, as Home Assistant has it.
            slug if slug.is_empty() => "unknown".to_owned(),
            slug => slug,
        },
        key: id.clone().unwrap_or_else(|| slugify(&name)),
        name: Some(name),
        icon,
        settings: Any::Scene(Settings { id, wanted }),
        is_made: false,
    })
}

fn read_state(node: &Node, id: &str, found: &mut Findings) -> Option<Shown> {
    if has_tag(node, found) {
        return None;
    }
    let state = node.field("state").unwrap_or(node);
    let shown = shown(&node.json());
    if shown.is_none() {
        let hint = match &state.value {
            Yaml::Text { text, .. } => format!("; write it in quotes: `\"{}\"`", cut(text)),
            _ => String::new(),
        };
        let what = format!("`{id}` needs a state, and that is a text{hint}");
        found.tell(state.line, what);
    }
    shown
}

/// `info`, a state or a block with `state` and attributes, as a state. In a
/// file `on` without quotes is a yes.
pub fn shown(info: &Value) -> Option<Shown> {
    let (state, attributes) = match info {
        Value::Object(info) => {
            let mut info = info.clone();
            (info.remove("state")?, info.into_iter().collect())
        }
        state => (state.clone(), Attributes::new()),
    };
    let state = match state {
        Value::Bool(yes) => if yes { "on" } else { "off" }.to_owned(),
        Value::String(state) => state,
        _ => return None,
    };
    Some(Shown { state, attributes })
}

/// The states in `data` of a call, by the ids of the entities.
fn wanted(data: &Data) -> Result<Option<Wanted>, String> {
    given(data, "entities", "entities, each with a state", |value| {
        let read = |(id, info): (&String, &Value)| {
            let id = id.to_lowercase();
            Some((valid_entity_id(&id).then_some(id)?, shown(info)?))
        };
        value.as_object()?.iter().map(read).collect()
    })
}

/// What `scene.apply` is given: the states, and how long it takes.
pub fn applied(data: &Value) -> Result<(Wanted, Option<f64>), String> {
    let data = named(data)?;
    only(&data, &["entities", "transition"])?;
    let wanted = wanted(&data)?.ok_or("needs `entities`, each with a state")?;
    Ok((wanted, transition(&data)?))
}

/// What `scene.create` is given.
pub struct New {
    pub id: String,
    pub wanted: Wanted,
    /// The entities that should be as they are now.
    pub as_now: Vec<String>,
}

pub fn created(data: &Value) -> Result<New, String> {
    const IDS: &str = "ids of entities";
    let data = named(data)?;
    only(&data, &["scene_id", "entities", "snapshot_entities"])?;
    let id = needed(&data, "scene_id", "small letters, digits and `_`", |id| {
        let id = value::text(id)?;
        (!id.is_empty() && slugify(&id) == id).then_some(id)
    })?;
    let as_now = given(&data, "snapshot_entities", IDS, |ids| {
        let ids: Vec<String> = match ids {
            Value::String(ids) => ids.split(',').map(|id| id.trim().to_lowercase()).collect(),
            Value::Array(ids) => {
                let ids = ids.iter().map(|id| id.as_str().map(str::to_lowercase));
                ids.collect::<Option<_>>()?
            }
            _ => return None,
        };
        ids.iter().all(|id| valid_entity_id(id)).then_some(ids)
    })?;
    let wanted = wanted(&data)?;
    if wanted.is_none() && as_now.is_none() {
        return Err("needs `entities` or `snapshot_entities`".to_owned());
    }
    let (wanted, as_now) = (wanted.unwrap_or_default(), as_now.unwrap_or_default());
    if let Some(id) = as_now.iter().find(|id| wanted.contains_key(*id)) {
        return Err(format!(
            "has `{id}` in `entities` and in `snapshot_entities`"
        ));
    }
    Ok(New { id, wanted, as_now })
}

fn named(data: &Value) -> Result<Map<String, Value>, String> {
    data.as_object()
        .cloned()
        .ok_or_else(|| "takes names with values".to_owned())
}

pub struct Scene {
    settings: Settings,
    turned_on: Option<String>,
}

impl Scene {
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            turned_on: None,
        }
    }
}

impl Helper for Scene {
    fn shown(&self) -> Saved {
        let entities: Vec<&String> = self.settings.wanted.keys().collect();
        let mut attributes = Attributes::from([("entity_id".to_owned(), json!(entities))]);
        if let Some(id) = &self.settings.id {
            attributes.insert("id".to_owned(), json!(id));
        }
        // Not in Home Assistant. A page asks before it lets people in.
        let opens = |(id, wanted): &(&String, &Shown)| {
            id.split_once('.')
                .is_some_and(|(domain, _)| reach::opens(domain, wanted))
        };
        let opened = self.settings.wanted.iter().filter(opens);
        let opened: Vec<&String> = opened.map(|(id, _)| id).collect();
        if !opened.is_empty() {
            attributes.insert("opens".to_owned(), json!(opened));
        }
        Saved {
            state: self.turned_on.clone().unwrap_or_else(|| UNKNOWN.to_owned()),
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        let state = saved.map(|saved| saved.state.clone());
        self.turned_on = state.filter(|state| state != UNKNOWN);
        Done::written()
    }

    fn change(&mut self, settings: &Any, _now: &Now) -> Done {
        if let Any::Scene(settings) = settings {
            self.settings = settings.clone();
        }
        Done::written()
    }

    fn serve(&mut self, _service: &str, data: &Data, now: &Now) -> Result<Done, String> {
        self.turned_on = Some(iso(now.moment));
        Ok(Done {
            write: true,
            act: Some(Act::Reach {
                wanted: self.settings.wanted.clone(),
                transition: transition(data)?,
            }),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page asks before it lets people in, and whoever locks up is not asked.
    #[test]
    fn a_scene_says_what_it_opens() -> Result<(), Box<dyn std::error::Error>> {
        let opens = |entities: Value| -> Result<Option<Value>, Box<dyn std::error::Error>> {
            let entities = json!({ "entities": entities });
            let (wanted, _) = applied(&entities)?;
            let scene = Scene::new(Settings { id: None, wanted });
            Ok(scene.shown().attributes.get("opens").cloned())
        };
        for (entities, expected) in [
            (json!({ "cover.a": "open" }), Some(json!(["cover.a"]))),
            (json!({ "cover.a": "opening" }), Some(json!(["cover.a"]))),
            (
                json!({ "cover.a": { "state": "closed", "current_position": 30 } }),
                Some(json!(["cover.a"])),
            ),
            (
                json!({ "cover.a": { "state": "closed", "current_position": "30" } }),
                Some(json!(["cover.a"])),
            ),
            (
                json!({ "cover.a": { "state": "closed", "current_tilt_position": 30 } }),
                Some(json!(["cover.a"])),
            ),
            (
                json!({ "lock.b": "unlocked", "lock.a": "open", "light.a": "on" }),
                Some(json!(["lock.a", "lock.b"])),
            ),
            (json!({ "lock.a": "unlocking" }), Some(json!(["lock.a"]))),
            (json!({ "lock.a": "opening" }), Some(json!(["lock.a"]))),
            // Home Assistant has no such attribute, so it is there only if it
            // has something to say.
            (json!({ "cover.a": "closed", "lock.a": "locked" }), None),
            (
                json!({ "cover.a": { "state": "closed", "current_position": 0 } }),
                None,
            ),
            (json!({ "light.a": "open", "switch.a": "on" }), None),
            (json!({}), None),
        ] {
            let what = entities.to_string();
            assert_eq!(opens(entities)?, expected, "{what}");
        }
        Ok(())
    }
}

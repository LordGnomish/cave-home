// SPDX-License-Identifier: Apache-2.0
// Portions of aiohue (Apache-2.0): copyright 2018 Paulus Schoutsen
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/v2/controllers/base.py (_handle_event, __handle_reconnect)
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/util.py (update_dataclass)
//! Everything a bridge has said about itself, kept up to date by its events.
//!
//! An event names only what has changed, so it is merged into what is known.
//! The resources are kept as the bridge sends them: a field that a newer
//! version of the bridge adds or leaves out does not lose a lamp.

use crate::v2::events::{EventType, HueEvent};
use serde_json::Value;
use std::collections::BTreeMap;

/// The resources of a bridge, by their id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resources(BTreeMap<String, Value>);

/// What an event has done besides changing what was known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// It was about something that is not known. A look at everything will say
    /// what that is.
    pub unknown: bool,
    /// The ids of what is no longer there.
    pub deleted: Vec<String>,
}

impl Resources {
    /// The answer to a request for everything. What has no id is left out.
    #[must_use]
    pub fn from_list(list: Vec<Value>) -> Self {
        let named = list
            .into_iter()
            .filter_map(|resource| Some((text(&resource, "id")?.to_owned(), resource)));
        Self(named.collect())
    }

    /// Have what `event` says in here.
    #[must_use = "what is deleted or unknown needs to be seen to"]
    pub fn apply(&mut self, event: &HueEvent) -> Applied {
        let mut applied = Applied::default();
        for change in &event.data {
            let Some(id) = text(change, "id").or_else(|| text(change, "rid")) else {
                continue;
            };
            match event.kind {
                EventType::ResourceAdded => {
                    self.0.insert(id.to_owned(), change.clone());
                }
                EventType::ResourceUpdated => match self.0.get_mut(id) {
                    Some(known) => merge(known, change),
                    None => applied.unknown = true,
                },
                EventType::ResourceDeleted => {
                    self.0.remove(id);
                    applied.deleted.push(id.to_owned());
                }
                EventType::Connected | EventType::Disconnected | EventType::Reconnected => {}
            }
        }
        applied
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Value> {
        self.0.get(id)
    }

    /// The resources of the type `kind`, `light` say, in the order of their
    /// ids.
    pub fn of_type<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = (&'a str, &'a Value)> {
        self.0
            .iter()
            .filter(move |(_, resource)| text(resource, "type") == Some(kind))
            .map(|(id, resource)| (id.as_str(), resource))
    }
}

/// The text in the field `name` of `resource`.
fn text<'a>(resource: &'a Value, name: &str) -> Option<&'a str> {
    resource.get(name)?.as_str()
}

/// Have in `known` what `change` says. A `null` says nothing.
fn merge(known: &mut Value, change: &Value) {
    match (known, change) {
        (_, Value::Null) => {}
        (Value::Object(known), Value::Object(change)) => {
            for (name, value) in change {
                match known.get_mut(name) {
                    Some(before) => merge(before, value),
                    None => {
                        known.insert(name.clone(), value.clone());
                    }
                }
            }
        }
        (known, value) => known.clone_from(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::events::{EventType, HueEvent};
    use serde_json::json;

    fn event(kind: EventType, data: Vec<Value>) -> HueEvent {
        HueEvent {
            id: "e".to_owned(),
            creationtime: String::new(),
            kind,
            data,
        }
    }

    fn one_lamp() -> Resources {
        Resources::from_list(vec![json!({
            "id": "l1", "type": "light",
            "on": {"on": true},
            "dimming": {"brightness": 50.2, "min_dim_level": 0.2},
            "color_temperature": {"mirek": 366, "mirek_valid": true},
        })])
    }

    #[test]
    fn an_update_changes_what_it_names_and_nothing_else() {
        let mut home = one_lamp();
        let change = json!({"id": "l1", "type": "light", "dimming": {"brightness": 80.0}});
        let applied = home.apply(&event(EventType::ResourceUpdated, vec![change]));
        assert_eq!(applied, Applied::default());
        let lamp = home.get("l1").cloned().unwrap_or_default();
        assert_eq!(lamp["on"], json!({"on": true}));
        assert_eq!(
            lamp["dimming"],
            json!({"brightness": 80.0, "min_dim_level": 0.2})
        );
    }

    #[test]
    fn a_null_in_an_update_leaves_the_value_as_it_is() {
        let mut home = one_lamp();
        let change = json!({
            "id": "l1", "type": "light",
            "color_temperature": {"mirek": null, "mirek_valid": false},
        });
        let _ = home.apply(&event(EventType::ResourceUpdated, vec![change]));
        assert_eq!(
            home.get("l1").map(|lamp| &lamp["color_temperature"]),
            Some(&json!({"mirek": 366, "mirek_valid": false}))
        );
    }

    #[test]
    fn a_list_in_an_update_takes_the_place_of_the_one_before() {
        let room = json!({"id": "r1", "type": "room", "children": [{"rid": "d1"}, {"rid": "d2"}]});
        let mut home = Resources::from_list(vec![room]);
        let change = json!({"id": "r1", "type": "room", "children": [{"rid": "d2"}]});
        let _ = home.apply(&event(EventType::ResourceUpdated, vec![change]));
        assert_eq!(
            home.get("r1").map(|room| &room["children"]),
            Some(&json!([{"rid": "d2"}]))
        );
    }

    #[test]
    fn things_are_added_and_deleted() {
        let mut home = one_lamp();
        let new = json!({"id": "l2", "type": "light", "on": {"on": false}});
        let _ = home.apply(&event(EventType::ResourceAdded, vec![new]));
        assert_eq!(home.of_type("light").count(), 2);
        let gone = json!({"id": "l1", "type": "light"});
        let applied = home.apply(&event(EventType::ResourceDeleted, vec![gone]));
        assert_eq!(applied.deleted, ["l1"]);
        assert_eq!(
            home.of_type("light").map(|(id, _)| id).collect::<Vec<_>>(),
            ["l2"]
        );
    }

    #[test]
    fn an_update_of_something_unknown_is_told() {
        let mut home = one_lamp();
        let change = json!({"id": "l9", "type": "light", "on": {"on": true}});
        let applied = home.apply(&event(EventType::ResourceUpdated, vec![change]));
        assert!(applied.unknown);
        assert!(home.get("l9").is_none());
    }

    #[test]
    fn what_has_no_id_is_left_out() {
        let home = Resources::from_list(vec![json!({"type": "light"}), json!(3), json!(null)]);
        assert_eq!(home.of_type("light").count(), 0);
    }
}

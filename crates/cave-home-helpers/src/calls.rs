// SPDX-License-Identifier: Apache-2.0
//! Whom a call of a service is for, and what it says besides
//! (`helpers/config_validation.py` and `helpers/service.py`, release
//! 2026.5.2).

use crate::kinds::Data;
use serde_json::Value;

/// The entities a call names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Targets {
    /// All that have the service.
    All,
    Named {
        entities: Vec<String>,
        rooms: Vec<String>,
    },
}

/// The targets in `data`, and what else is in it.
pub fn split(data: &Value) -> Result<(Targets, Data), String> {
    let mut data = match data {
        Value::Null => Data::new(),
        Value::Object(data) => data.clone(),
        _ => return Err("takes names with values".to_owned()),
    };
    for name in ["device_id", "floor_id", "label_id"] {
        if data.contains_key(name) {
            return Err(format!(
                "cannot be for a `{name}` yet; name the entities or a room"
            ));
        }
    }
    let (entities, rooms) = (data.remove("entity_id"), data.remove("area_id"));
    if entities.is_none() && rooms.is_none() {
        return Err("needs an `entity_id`".to_owned());
    }
    let word = entities.as_ref().and_then(Value::as_str);
    let is_word = |word: &str, wanted: &str| word.trim().eq_ignore_ascii_case(wanted);
    if word.is_some_and(|word| is_word(word, "all")) {
        return Ok((Targets::All, data));
    }
    let entities = entities.filter(|given| {
        let word = given.as_str();
        !word.is_some_and(|word| is_word(word, "none"))
    });
    let mut named = Vec::new();
    for id in listed(entities.as_ref())? {
        let id = id.to_lowercase();
        if !cave_home_automation::state::valid_entity_id(&id) {
            return Err(format!("cannot be for `{id}`, which is no entity id"));
        }
        if !named.contains(&id) {
            named.push(id);
        }
    }
    let targets = Targets::Named {
        entities: named,
        rooms: listed(rooms.as_ref())?,
    };
    Ok((targets, data))
}

/// Ids in a list, or in a text with commas between them.
fn listed(given: Option<&Value>) -> Result<Vec<String>, String> {
    let no_id = |value: &Value| format!("cannot be for {value}, which is no id");
    match given {
        None => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(text.split(',').map(|id| id.trim().to_owned()).collect()),
        Some(Value::Array(ids)) => ids
            .iter()
            .map(|id| id.as_str().map(str::to_owned).ok_or_else(|| no_id(id)))
            .collect(),
        Some(other) => Err(no_id(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::{Targets, split};
    use serde_json::json;

    #[test]
    fn a_call_says_whom_it_is_for() {
        let named = |entities: &[&str], rooms: &[&str]| Targets::Named {
            entities: entities.iter().map(|&id| id.to_owned()).collect(),
            rooms: rooms.iter().map(|&id| id.to_owned()).collect(),
        };
        for (data, targets) in [
            (json!({"entity_id": "timer.a"}), named(&["timer.a"], &[])),
            (
                json!({"entity_id": "timer.a, Timer.B,timer.a"}),
                named(&["timer.a", "timer.b"], &[]),
            ),
            (json!({"entity_id": ["timer.a"]}), named(&["timer.a"], &[])),
            (json!({"entity_id": "all"}), Targets::All),
            (json!({"entity_id": "none"}), named(&[], &[])),
            (json!({"area_id": "hall"}), named(&[], &["hall"])),
        ] {
            let split = split(&data).map(|(targets, _)| targets);
            assert_eq!(split, Ok(targets), "{data}");
        }
        for data in [
            json!({}),
            json!(3),
            json!({"entity_id": 3}),
            json!({"entity_id": "timer"}),
            json!({"entity_id": ["all"]}),
            json!({"entity_id": "timer.a", "label_id": "x"}),
        ] {
            assert!(split(&data).is_err(), "{data}");
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/v2/controllers/base.py (_handle_event, __handle_reconnect)
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/util.py (update_dataclass)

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

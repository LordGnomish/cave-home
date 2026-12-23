// SPDX-License-Identifier: Apache-2.0
//! Whom a call is for: entities, rooms and devices, one or several of each
//! (`helpers/target.py` and `entity_service_call` in `helpers/service.py` of
//! Home Assistant 2026.5.2).

use crate::support::{Scratch, TestError, TestResult, device, entity, has_run, notes};
use cave_home_automation::rules;
use cave_home_hub::command::{Command, Cover};
use cave_home_hub::feature::cover;
use cave_home_hub::{Attributes, EntityCategory, Event, HassError, Home};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::channel;
use tokio::sync::mpsc::UnboundedReceiver;

/// A home in which something happens, and who has been asked for what.
struct House {
    home: Home,
    _scratch: Scratch,
    asked: BTreeMap<String, UnboundedReceiver<Command>>,
}

impl House {
    /// Two rooms, `kitchen` and `hall`, and in them:
    ///
    /// - `light.stove` of its own, in the kitchen
    /// - `light.board` and `switch.board` of the device `board`, which is in
    ///   the kitchen
    /// - `light.door` of the same device, which itself is in the hall
    /// - `cover.blind` and `sensor.heat`, which takes no commands, in the
    ///   kitchen
    /// - `light.garden`, in no room
    fn new() -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let mut house = Self {
            home: scratch.home()?,
            _scratch: scratch,
            asked: BTreeMap::new(),
        };
        for room in ["Kitchen", "Hall"] {
            house.home.areas().create(room)?;
        }
        for (id, of, room) in [
            ("light.stove", None, Some("kitchen")),
            ("light.board", Some("board"), None),
            ("switch.board", Some("board"), None),
            ("light.door", Some("board"), Some("hall")),
            ("cover.blind", None, Some("kitchen")),
            ("sensor.heat", None, Some("kitchen")),
            ("light.garden", None, None),
        ] {
            let (domain, name) = id.split_once('.').ok_or("no id")?;
            let mut new = entity(domain, id, name);
            new.device = of.map(device);
            let (control, asked) = notes();
            let control = control.filter(|_| domain != "sensor");
            assert_eq!(house.home.add_entity(new, control)?, id);
            house.home.report(id, "off", Attributes::new())?;
            house.home.entities().set_area(id, room)?;
            house.asked.insert(id.to_owned(), asked);
        }
        let board = house.board();
        house.home.devices().set_area(&board, Some("kitchen"))?;
        Ok(house)
    }

    /// The id of the device `board`.
    fn board(&self) -> String {
        let devices = self.home.devices().list();
        devices.into_iter().map(|device| device.id).collect()
    }

    /// Call `service` with `data`. Returns who has been asked.
    async fn call(&mut self, service: &str, data: Value) -> Result<Vec<&str>, HassError> {
        let (domain, service) = service.split_once('.').unwrap_or_default();
        let services = self.home.services();
        let answer = services.call(domain, service, Some(data), None, false);
        let answer = answer.await;
        let asked = self.asked();
        answer.map(|_| asked)
    }

    /// Who has been asked for something since the last look.
    fn asked(&mut self) -> Vec<&str> {
        let asked = self.asked.iter_mut();
        let asked = asked.filter_map(|(id, asked)| {
            let command = asked.try_recv().is_ok();
            command.then_some(id.as_str())
        });
        asked.collect()
    }
}

#[tokio::test]
async fn a_call_is_for_entities_rooms_and_devices_and_all_of_them_together() -> TestResult {
    let mut house = House::new()?;
    let board = house.board();
    let kitchen: &[&str] = &["light.board", "light.stove"];
    let whole_board: &[&str] = &["light.board", "light.door"];
    let all: &[&str] = &["light.board", "light.door", "light.garden", "light.stove"];
    for (target, expected) in [
        (json!({ "area_id": "kitchen" }), kitchen),
        (json!({ "area_id": ["kitchen"] }), kitchen),
        // The room of the entity counts more than that of its device.
        (json!({ "area_id": "hall" }), &["light.door"]),
        (
            json!({ "area_id": ["hall", "kitchen"] }),
            &["light.board", "light.door", "light.stove"],
        ),
        (json!({ "device_id": board }), whole_board),
        (
            json!({ "device_id": [board], "area_id": "hall" }),
            whole_board,
        ),
        (
            json!({ "area_id": "hall", "entity_id": "light.garden" }),
            &["light.door", "light.garden"],
        ),
        (
            json!({ "area_id": "hall", "entity_id": ["light.door"] }),
            &["light.door"],
        ),
        // Nobody by one name, and somebody by another.
        (
            json!({ "area_id": "none", "device_id": null, "entity_id": "light.door" }),
            &["light.door"],
        ),
        (
            json!({ "area_id": "hall", "entity_id": "none" }),
            &["light.door"],
        ),
        (json!({ "area_id": "none" }), &[]),
        (json!({ "device_id": [] }), &[]),
        // Everything, wherever it is.
        (json!({ "area_id": "hall", "entity_id": "all" }), all),
    ] {
        let asked = house.call("light.turn_on", target.clone()).await?;
        assert_eq!(asked, expected, "{target}");
    }
    Ok(())
}

/// A room or a device that is not there is a line in the log, like an entity,
/// and the call goes on for the others.
/// However somebody has written it, whoever listens reads it in one form: lists
/// of what is there.
#[tokio::test]
async fn the_event_of_a_call_says_whom_it_is_for() -> TestResult {
    let mut house = House::new()?;
    let (sender, heard) = channel();
    let _listening = house.home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data["service_data"].clone());
        }),
    );
    for (given, expected) in [
        (
            json!({ "entity_id": "Light.Stove, light.stove" }),
            json!({ "entity_id": ["light.stove"] }),
        ),
        (json!({ "entity_id": "ALL" }), json!({ "entity_id": "all" })),
        (json!({ "entity_id": "none" }), json!({ "entity_id": [] })),
        (json!({ "area_id": "none" }), json!({ "entity_id": [] })),
        (json!({ "area_id": "hall" }), json!({ "area_id": ["hall"] })),
        (json!({ "device_id": "x" }), json!({ "device_id": ["x"] })),
        (
            json!({ "entity_id": [], "area_id": "hall", "device_id": ["x"] }),
            json!({ "area_id": ["hall"], "device_id": ["x"] }),
        ),
        (
            json!({ "entity_id": "light.stove", "area_id": "hall" }),
            json!({ "entity_id": ["light.stove"], "area_id": ["hall"] }),
        ),
    ] {
        house.call("light.turn_off", given.clone()).await?;
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [expected], "{given}");
    }
    // A general service, and the one it has passed the call on to.
    let given = json!({ "entity_id": "Light.Stove, light.stove" });
    let expected = json!({ "entity_id": ["light.stove"] });
    house.call("homeassistant.turn_off", given).await?;
    let heard: Vec<Value> = heard.try_iter().collect();
    assert_eq!(heard, [expected.clone(), expected]);
    Ok(())
}

#[tokio::test]
async fn what_is_not_there_is_left_out() -> TestResult {
    let mut house = House::new()?;
    for target in [
        json!({ "area_id": ["attic", "hall"] }),
        json!({ "area_id": "hall", "device_id": "nothing" }),
        json!({ "area_id": "hall", "entity_id": "light.ghost" }),
    ] {
        let asked = house.call("light.turn_on", target.clone()).await?;
        assert_eq!(asked, ["light.door"], "{target}");
    }
    house.home.set_available("light.door", false)?;
    let hall = json!({ "area_id": "hall" });
    let nobody: [&str; 0] = [];
    assert_eq!(house.call("light.turn_on", hall).await?, nobody);
    // A room is no entity and an entity no room.
    let wrong = json!({ "area_id": "light.door", "device_id": "kitchen" });
    assert_eq!(house.call("light.turn_on", wrong).await?, nobody);
    Ok(())
}

/// Whoever moves the covers of a room to the middle does not mean the one that
/// cannot do that. Whoever names it does.
#[tokio::test]
async fn what_cannot_do_it_is_an_error_only_by_its_name() -> TestResult {
    let mut house = House::new()?;
    let (control, mut asked) = notes();
    let blind = house
        .home
        .add_entity(entity("cover", "2", "other"), control)?;
    house.home.entities().set_area(&blind, Some("kitchen"))?;
    let can = ("supported_features".to_owned(), json!(cover::SET_POSITION));
    house.home.report(&blind, "open", Attributes::from([can]))?;
    let position = |mut target: Value| {
        target["position"] = json!(50);
        target
    };
    let service = "cover.set_cover_position";
    let kitchen = position(json!({ "area_id": "kitchen" }));
    let nobody: [&str; 0] = [];
    assert_eq!(house.call(service, kitchen).await?, nobody);
    let command = asked.try_recv()?;
    assert!(matches!(command, Command::Cover(Cover::Position(_))));

    for target in [
        json!({ "entity_id": ["cover.other", "cover.blind"] }),
        json!({ "area_id": "kitchen", "entity_id": "cover.blind" }),
    ] {
        let refused = house.call(service, position(target.clone())).await;
        let Err(HassError::Other(message)) = refused else {
            return Err(format!("{target}: {refused:?}").into());
        };
        assert_eq!(message, "cover.blind: the device cannot do that");
        // Nobody has been asked then.
        assert!(asked.is_empty(), "{target}");
    }
    Ok(())
}

/// The general services find what can be switched in a room by themselves.
#[tokio::test]
async fn a_general_service_is_for_rooms_as_well() -> TestResult {
    let mut house = House::new()?;
    let kitchen = json!({ "area_id": "kitchen" });
    let switched = ["light.board", "light.stove", "switch.board"];
    let asked = house.call("homeassistant.turn_on", kitchen.clone()).await?;
    assert_eq!(asked, switched);
    // A cover has no service of that name, but this one.
    let asked = house.call("homeassistant.toggle", kitchen).await?;
    assert_eq!(
        asked,
        ["cover.blind", "light.board", "light.stove", "switch.board"]
    );
    let more = json!({ "area_id": "hall", "entity_id": ["light.garden", "switch.board"] });
    let asked = house.call("homeassistant.turn_off", more).await?;
    assert_eq!(asked, ["light.door", "light.garden", "switch.board"]);
    // Nothing is in there, or there is no such room.
    house.home.areas().create("Attic")?;
    for room in ["attic", "cellar"] {
        let asked = house.call("homeassistant.turn_on", json!({ "area_id": room }));
        assert!(asked.await?.is_empty(), "{room}");
    }
    Ok(())
}

/// From the text of a file to what the devices are asked for.
#[tokio::test]
async fn a_rule_can_be_for_a_room() -> TestResult {
    let mut house = House::new()?;
    let text = r#"
- id: evening
  triggers:
    - trigger: state
      entity_id: switch.board
      to: "on"
  actions:
    - action: light.turn_on
      target:
        area_id: kitchen
        entity_id: light.garden
"#;
    let file = rules::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    house.home.report("switch.board", "on", Attributes::new())?;
    has_run(&house.home, "evening", 1).await?;
    assert_eq!(
        house.asked(),
        ["light.board", "light.garden", "light.stove"]
    );
    Ok(())
}

#[tokio::test]
async fn what_is_no_target_is_refused() -> TestResult {
    let mut house = House::new()?;
    for (target, why) in [
        (json!({}), "whom it is for"),
        (
            json!({ "area_id": 5 }),
            "an id or a list of ids for `area_id`",
        ),
        (
            json!({ "device_id": [5] }),
            "an id or a list of ids for `device_id`",
        ),
        (
            json!({ "floor_id": "ground" }),
            "your home has no floors yet",
        ),
        (
            json!({ "entity_id": "light.door", "label_id": ["old"] }),
            "your home has no labels yet",
        ),
    ] {
        for service in ["light.turn_on", "cover.open_cover", "homeassistant.turn_on"] {
            if service == "homeassistant.turn_on" && target == json!({}) {
                continue;
            }
            let refused = house.call(service, target.clone()).await;
            let Err(HassError::ServiceValidationError(message)) = refused else {
                return Err(format!("{service} {target}: {refused:?}").into());
            };
            assert!(message.starts_with(service), "{message}");
            assert!(message.contains(why), "{target}: {message}");
        }
    }
    Ok(())
}

/// Whoever switches off everything in the kitchen does not mean what is only set
/// up there: that its sensor notices who moves.
#[tokio::test]
async fn a_setting_is_only_asked_when_it_is_named() -> TestResult {
    let mut house = House::new()?;
    let id = "switch.sensor";
    let (control, asked) = notes();
    let mut new = entity("switch", id, "sensor");
    new.device = Some(device("board"));
    let own = house.home.add_setting(new.clone(), control)?;
    assert_eq!(own.id().as_deref(), Some(id));
    own.report("on", Attributes::new())?;
    house.asked.insert(id.to_owned(), asked);
    let entry = house.home.entities().get(id).ok_or("it is not there")?;
    assert_eq!(entry.entity_category, Some(EntityCategory::Config));

    let board = house.board();
    for target in [json!({"area_id": "kitchen"}), json!({ "device_id": board })] {
        let asked = house.call("switch.turn_off", target.clone()).await?;
        assert_eq!(asked, ["switch.board"], "{target}");
    }
    for target in [
        json!({ "entity_id": id }),
        json!({"entity_id": id, "area_id": "hall"}),
    ] {
        let asked = house.call("switch.turn_off", target.clone()).await?;
        assert_eq!(asked, [id], "{target}");
    }
    let asked = house.call("switch.turn_off", json!({"entity_id": "all"}));
    assert_eq!(asked.await?, ["switch.board", id]);

    // It stays one when its device is another, and is none when it is added as
    // everything else.
    new.device = Some(device("another"));
    house.home.add_setting(new.clone(), None)?;
    let entry = house.home.entities().get(id).ok_or("it is not there")?;
    assert_eq!(entry.entity_category, Some(EntityCategory::Config));
    house.home.add(new, None)?;
    let entry = house.home.entities().get(id).ok_or("it is not there")?;
    assert_eq!(entry.entity_category, None);
    Ok(())
}

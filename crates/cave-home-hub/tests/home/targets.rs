// SPDX-License-Identifier: Apache-2.0
//! Whom a call is for: entities, rooms and devices, one or several of each
//! (`helpers/target.py` and `entity_service_call` in `helpers/service.py` of
//! Home Assistant).

use crate::support::{
    Scratch, TestError, TestResult, add, attributes, call, device, entity, has_run, notes, room,
};
use cave_home_automation::rules;
use cave_home_hub::command::{Command, Cover, Fan, Percent, Siren, TurnOff, TurnOn};
use cave_home_hub::feature::{climate, cover, fan, light, siren};
use cave_home_hub::service::{EntityService, Whom};
use cave_home_hub::{
    Attributes, BoxFuture, Control, ControlError, EntityCategory, Event, HassError, Home,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::ready;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;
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

/// What stands in `exclude` is not asked, however the call has found it: by its
/// name, in its room or as one of all (`_async_extract_excluded`).
#[tokio::test]
async fn a_call_leaves_out_what_stands_in_exclude() -> TestResult {
    let mut house = House::new()?;
    let board = house.board();
    for (target, but, expected) in [
        (
            json!({ "area_id": "kitchen" }),
            json!({ "entity_id": "light.stove" }),
            &["light.board"][..],
        ),
        (
            json!({ "area_id": ["hall", "kitchen"] }),
            json!({ "entity_id": ["Light.Stove", "light.board"] }),
            &["light.door"],
        ),
        // The room of an entity counts more than that of its device here too.
        (
            json!({ "entity_id": "all" }),
            json!({ "area_id": "kitchen" }),
            &["light.door", "light.garden"],
        ),
        (
            json!({ "entity_id": "all" }),
            json!({ "device_id": board }),
            &["light.garden", "light.stove"],
        ),
        (
            json!({ "entity_id": "ALL" }),
            json!({ "entity_id": "light.garden", "area_id": ["hall"], "device_id": [] }),
            &["light.board", "light.stove"],
        ),
        (
            json!({ "device_id": board }),
            json!({ "area_id": "hall" }),
            &["light.board"],
        ),
        (
            json!({ "entity_id": ["light.stove", "light.garden"] }),
            json!({ "area_id": "kitchen" }),
            &["light.garden"],
        ),
        // Everybody.
        (
            json!({ "entity_id": "light.stove", "area_id": "hall" }),
            json!({ "entity_id": ["light.stove", "light.door"] }),
            &[],
        ),
        // Nobody: of another room, of another kind, or not there at all.
        (json!({ "area_id": "hall" }), json!({}), &["light.door"]),
        (
            json!({ "area_id": "hall" }),
            json!({ "area_id": "none", "entity_id": [], "device_id": null }),
            &["light.door"],
        ),
        (
            json!({ "area_id": "kitchen" }),
            json!({ "area_id": "hall", "entity_id": "switch.board" }),
            &["light.board", "light.stove"],
        ),
        (
            json!({ "area_id": "hall" }),
            json!({ "area_id": "attic", "entity_id": "light.ghost", "device_id": "x" }),
            &["light.door"],
        ),
    ] {
        let mut data = target.clone();
        data["exclude"] = but.clone();
        let asked = house.call("light.turn_on", data).await?;
        assert_eq!(asked, expected, "{target} but {but}");
    }
    Ok(())
}

/// Leaving it out is no mistake: nobody is told that it cannot do it.
#[tokio::test]
async fn what_is_left_out_does_not_fail_the_call() -> TestResult {
    let mut house = House::new()?;
    house.home.set_available("light.stove", false)?;
    let target = json!({
        "entity_id": ["cover.blind", "sensor.heat"], "exclude": { "entity_id": "cover.blind" },
    });
    let mut data = target.clone();
    data["position"] = json!(50);
    let asked = house.call("cover.set_cover_position", data).await?;
    assert!(asked.is_empty(), "{asked:?}");
    // By a general service neither, for each kind of device in the room.
    for (service, but, expected) in [
        (
            "homeassistant.turn_off",
            json!({ "entity_id": "light.board" }),
            &["switch.board"][..],
        ),
        (
            "homeassistant.toggle",
            json!({ "device_id": house.board() }),
            &["cover.blind"],
        ),
    ] {
        let target = json!({ "area_id": "kitchen", "exclude": but });
        let asked = house.call(service, target.clone()).await?;
        assert_eq!(asked, expected, "{service} {target}");
    }
    let named = json!({
        "entity_id": ["light.garden", "switch.board", "light.door"],
        "exclude": { "area_id": "hall" },
    });
    let asked = house.call("homeassistant.turn_on", named).await?;
    assert_eq!(asked, ["light.garden", "switch.board"]);
    Ok(())
}

/// A group stands for what it has in `entity_id` (`helpers/group.py`). One of
/// lights can be asked itself, and one of anything cannot.
#[tokio::test]
async fn a_group_stands_for_its_members_and_each_is_asked_once() -> TestResult {
    let mut house = House::new()?;
    for (id, members) in [
        ("group.inner", json!(["light.stove", "switch.board"])),
        (
            "group.outer",
            json!(["group.inner", "light.door", "group.outer"]),
        ),
        (
            "light.all_in_kitchen",
            json!(["light.stove", "light.board"]),
        ),
        ("light.others", json!(["light.stove", "light.garden"])),
        ("light.lamp", json!(["light.stove"])),
    ] {
        let (domain, name) = id.split_once('.').ok_or("no id")?;
        let mut new = entity(domain, id, name);
        if name != "lamp" {
            "group".clone_into(&mut new.platform);
        }
        let (control, asked) = notes();
        assert_eq!(house.home.add_entity(new, control)?, id);
        let members = attributes([("entity_id", members)]);
        house.home.report(id, "off", members)?;
        house.home.entities().set_area(id, Some("kitchen"))?;
        house.asked.insert(id.to_owned(), asked);
    }
    for (service, target, expected) in [
        (
            "light.turn_on",
            json!({ "entity_id": "group.outer" }),
            ["light.door", "light.stove"].as_slice(),
        ),
        (
            "homeassistant.turn_on",
            json!({ "entity_id": ["group.outer", "light.stove"] }),
            &["light.door", "light.stove", "switch.board"],
        ),
        // It is asked itself, also next to one of its members.
        (
            "light.turn_on",
            json!({ "entity_id": ["light.all_in_kitchen", "light.stove"] }),
            &["light.all_in_kitchen", "light.stove"],
        ),
        // Whoever means a room has all of its members already. One of them is
        // elsewhere, and what only looks like a group is none.
        (
            "light.turn_on",
            json!({ "area_id": "kitchen" }),
            &["light.board", "light.lamp", "light.others", "light.stove"],
        ),
        (
            "light.turn_on",
            json!({ "area_id": "kitchen", "entity_id": "light.all_in_kitchen" }),
            &[
                "light.all_in_kitchen",
                "light.board",
                "light.lamp",
                "light.others",
                "light.stove",
            ],
        ),
        // Who is left out does not go on with its group. The others in there do.
        (
            "light.turn_on",
            json!({ "area_id": "kitchen", "exclude": { "entity_id": "light.stove" } }),
            &["light.board", "light.garden", "light.lamp"],
        ),
        (
            "light.turn_on",
            json!({
                "entity_id": ["light.all_in_kitchen", "group.outer"],
                "exclude": { "entity_id": "light.stove" },
            }),
            &["light.board", "light.door"],
        ),
        (
            "light.turn_on",
            json!({
                "entity_id": "light.all_in_kitchen",
                "exclude": { "entity_id": "light.garden" },
            }),
            &["light.all_in_kitchen"],
        ),
        // A group is left out with all there is in it.
        (
            "light.turn_on",
            json!({ "area_id": "kitchen", "exclude": { "entity_id": "group.outer" } }),
            &["light.board", "light.garden", "light.lamp"],
        ),
        (
            "light.turn_on",
            json!({ "entity_id": "all", "exclude": { "entity_id": "light.all_in_kitchen" } }),
            &["light.door", "light.garden", "light.lamp"],
        ),
    ] {
        let asked = house.call(service, target.clone()).await?;
        assert_eq!(asked, expected, "{service} {target}");
    }
    Ok(())
}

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
        (
            json!({
                "area_id": "hall",
                "exclude": { "entity_id": "Light.Stove", "device_id": "x", "area_id": "none" },
            }),
            json!({
                "area_id": ["hall"],
                "exclude": { "entity_id": ["light.stove"], "device_id": ["x"] },
            }),
        ),
        (
            json!({ "entity_id": "all", "exclude": { "area_id": "hall" } }),
            json!({ "entity_id": "all", "exclude": { "area_id": ["hall"] } }),
        ),
        (
            json!({ "area_id": "hall", "exclude": { "entity_id": [] } }),
            json!({ "area_id": ["hall"] }),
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

/// A room or a device that is not there is a line in the log, like an entity,
/// and the call goes on for the others.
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

/// A device that cannot do what it is asked for, and says so only then.
struct Unable;

impl Control for Unable {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async { Err(ControlError::NotSupported) })
    }
}

/// The same for a device that has not said beforehand what it cannot do. The
/// others have been asked by then.
#[tokio::test]
async fn a_device_that_says_that_it_cannot_do_it_is_an_error_only_by_its_name() -> TestResult {
    let mut house = House::new()?;
    let unable = entity("cover", "2", "awning");
    let awning = house.home.add_entity(unable, Some(Arc::new(Unable)))?;
    house.home.entities().set_area(&awning, Some("kitchen"))?;
    house.home.report(&awning, "open", Attributes::new())?;
    for target in [
        json!({ "area_id": "kitchen" }),
        json!({ "entity_id": "all" }),
        json!({ "area_id": "kitchen", "entity_id": "cover.blind" }),
    ] {
        let asked = house.call("cover.stop_cover", target.clone()).await?;
        assert_eq!(asked, ["cover.blind"], "{target}");
    }
    let named = json!({ "entity_id": [awning, "cover.blind"] });
    let failed = house.call("cover.stop_cover", named).await;
    let said = failed.err().map(|error| error.to_string());
    let cannot = "cover.awning: the device cannot do that";
    assert_eq!(said.as_deref(), Some(cannot));
    assert_eq!(
        house.asked(),
        [] as [&str; 0],
        "it was asked with the others"
    );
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

/// The kitchen is to be at 40 % in the evening, and to go off slowly at night.
/// Its lamp can do both. The lamp over the sink cannot be dimmed and hangs on a
/// plug, and is switched with it: how bright and how slowly is not for a plug.
#[tokio::test]
async fn a_general_service_tells_each_kind_what_it_takes() -> TestResult {
    let (_scratch, home) = room("kitchen")?;
    let looks =
        json!({ "supported_color_modes": ["brightness"], "supported_features": light::TRANSITION });
    let (_, mut lamp) = add(&home, "light.table", "off", &looks)?;
    let (_, mut plug) = add(&home, "switch.sink", "off", &json!({}))?;
    let looks = json!({ "supported_features": fan::TURN_ON | fan::TURN_OFF | fan::SET_SPEED });
    let (_, mut hood) = add(&home, "fan.hood", "off", &looks)?;
    let (_, mut blind) = add(&home, "cover.blind", "open", &json!({}))?;
    let slowly = Some(Duration::from_secs(3));
    let on = |speed: Option<u8>| Fan::On {
        speed: speed.and_then(Percent::new),
        preset: None,
    };
    let bright = |level| {
        Command::TurnOn(TurnOn {
            brightness: NonZeroU8::new(level),
            ..TurnOn::default()
        })
    };
    let off = Command::TurnOff(TurnOff {
        transition: slowly,
        flash: None,
    });
    for (service, mut data, of_the_lamp, of_the_plug, of_the_hood) in [
        (
            "homeassistant.turn_on",
            json!({ "brightness_pct": 40 }),
            bright(102),
            Command::ON,
            on(None),
        ),
        (
            "homeassistant.turn_off",
            json!({ "transition": 3 }),
            off,
            Command::OFF,
            Fan::Off,
        ),
        // Each of them has one of its own.
        (
            "homeassistant.turn_on",
            json!({ "brightness": 7, "percentage": 25 }),
            bright(7),
            Command::ON,
            on(Some(25)),
        ),
    ] {
        data["area_id"] = json!("kitchen");
        call(&home, service, data.clone()).await?;
        assert_eq!(lamp.try_recv()?, of_the_lamp, "{service} {data}");
        assert_eq!(plug.try_recv()?, of_the_plug, "{service} {data}");
        assert_eq!(
            hood.try_recv()?,
            Command::Fan(of_the_hood),
            "{service} {data}"
        );
        // It has no service of that name.
        assert!(blind.try_recv().is_err(), "{service} {data}");
    }
    // Whoever names the plug says that it is to be dimmed, which it cannot be.
    let named = json!({ "area_id": "kitchen", "entity_id": "switch.sink", "brightness_pct": 40 });
    let answer = call(&home, "homeassistant.turn_on", named).await;
    let said = answer.err().map(|error| error.to_string());
    let refused = "service validation error: switch.turn_on does not take `brightness_pct`";
    assert_eq!(said.as_deref(), Some(refused));
    assert!(lamp.try_recv().is_ok() && hood.try_recv().is_ok());
    assert!(plug.try_recv().is_err());
    Ok(())
}

/// The living room goes on for the evening. The scenes that stand in it are other
/// evenings, the script has something of its own to do, and nobody wants to hear
/// the sirens. All of them go on when somebody names them. In Home Assistant they
/// go on with the room.
#[tokio::test]
async fn what_has_an_effect_of_its_own_goes_on_only_by_its_name() -> TestResult {
    let (_scratch, home) = room("living_room")?;
    let (_, mut lamp) = add(&home, "light.table", "off", &json!({}))?;
    let (_, mut plug) = add(&home, "switch.shelf", "off", &json!({}))?;
    let (_, mut film) = add(&home, "scene.film", "unknown", &json!({}))?;
    let (_, mut party) = add(&home, "scene.party", "unknown", &json!({}))?;
    let sounds = json!({ "supported_features": siren::TURN_ON | siren::TURN_OFF });
    let (_, mut window) = add(&home, "siren.window", "off", &sounds)?;
    let (_, mut door) = add(&home, "siren.door", "off", &sounds)?;
    add(&home, "script.tea", "off", &json!({}))?;
    // The scripts are somebody else's.
    let (sender, scripts) = channel();
    let offer = |name| {
        let sender = sender.clone();
        let service = EntityService::new("script", name, Whom::Domain("script"), |_| Ok(()));
        home.add_service(service, move |asked, ()| {
            let _ = sender.send((name, asked.entity.id));
            ready(Ok(None))
        })
    };
    let _offered = (offer("turn_on")?, offer("turn_off")?, offer("toggle")?);

    let there = |mut data: Value| {
        data["area_id"] = json!("living_room");
        data
    };
    for (service, more, both) in [
        ("turn_on", json!({}), Command::ON),
        ("turn_on", json!({ "brightness_pct": 30 }), Command::ON),
        ("toggle", json!({}), Command::ON),
        ("turn_off", json!({}), Command::OFF),
    ] {
        let general = format!("homeassistant.{service}");
        call(&home, &general, there(more)).await?;
        let is_off = both == Command::OFF;
        assert_eq!(plug.try_recv()?, both, "{service}");
        assert!(lamp.try_recv().is_ok(), "{service}");
        assert!(
            film.try_recv().is_err() && party.try_recv().is_err(),
            "{service}"
        );
        // They are quiet when everything goes off, and the script ends.
        let quiet = is_off.then_some(Command::Siren(Siren::Off));
        for siren in [&mut window, &mut door] {
            assert_eq!(siren.try_recv().ok(), quiet, "{service}");
        }
        let ended = is_off.then(|| ("turn_off", "script.tea".to_owned()));
        assert_eq!(scripts.try_recv().ok(), ended, "{service}");
    }

    let named = json!({ "entity_id": ["scene.film", "siren.door", "script.tea"] });
    call(&home, "homeassistant.turn_on", there(named)).await?;
    assert_eq!(film.try_recv()?, Command::Activate(None));
    assert!(matches!(door.try_recv()?, Command::Siren(Siren::On { .. })));
    assert_eq!(scripts.try_recv()?, ("turn_on", "script.tea".to_owned()));
    assert_eq!(
        (lamp.try_recv()?, plug.try_recv()?),
        (Command::ON, Command::ON)
    );
    // The other ones in the room are not meant by that.
    assert!(party.try_recv().is_err() && window.try_recv().is_err());
    Ok(())
}

/// Somebody goes to bed: the lamps of the hall go off, and with them the rule that
/// would put them on again. A rule is in no room, and its services take names
/// alone.
#[tokio::test]
async fn a_rule_goes_off_together_with_a_room() -> TestResult {
    let mut house = House::new()?;
    let text = "
- id: evening
  alias: Evening
  triggers:
    - trigger: state
      entity_id: switch.board
  actions:
    - action: light.turn_on
      target:
        area_id: hall
";
    let file = rules::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    let rule = "automation.evening";
    for (target, expected) in [
        (
            json!({ "entity_id": rule, "area_id": "hall" }),
            &["light.door"][..],
        ),
        (
            json!({ "entity_id": [rule, "light.stove"], "exclude": { "area_id": "kitchen" } }),
            &[],
        ),
    ] {
        assert!(house.home.states().is_state(rule, "on"), "{target}");
        let asked = house.call("homeassistant.turn_off", target.clone()).await?;
        assert_eq!(asked, expected, "{target}");
        assert!(house.home.states().is_state(rule, "off"), "{target}");
        let back = json!({ "entity_id": rule });
        house.call("homeassistant.turn_on", back).await?;
    }
    Ok(())
}

/// A field that nobody in the room takes is a slip, and then nobody is asked.
#[tokio::test]
async fn a_general_service_refuses_what_nobody_takes() -> TestResult {
    let (_scratch, home) = room("kitchen")?;
    let (_, mut plug) = add(&home, "switch.sink", "off", &json!({}))?;
    let kitchen = |name: &str, value: Value| {
        let mut data = json!({ "area_id": "kitchen" });
        data[name] = value;
        data
    };
    // There is only the plug yet.
    let answer = call(
        &home,
        "homeassistant.turn_on",
        kitchen("brightness_pct", json!(40)),
    );
    let answer = answer.await;
    assert!(
        matches!(answer, Err(HassError::ServiceValidationError(_))),
        "{answer:?}"
    );
    let (_, mut lamp) = add(&home, "light.table", "off", &json!({}))?;
    // For whomever the call is: nobody in any home takes this.
    let slip = || kitchen("brightnes", json!(7));
    let mut for_a_lamp = slip();
    for_a_lamp["entity_id"] = json!("light.table");
    for slip in [slip(), for_a_lamp, json!({ "brightnes": 7 })] {
        let answer = call(&home, "homeassistant.turn_on", slip).await;
        let said = answer.err().map(|error| error.to_string());
        let refused = "service validation error: homeassistant.turn_on does not take `brightnes`";
        assert_eq!(said.as_deref(), Some(refused));
        assert!(lamp.try_recv().is_err() && plug.try_recv().is_err());
    }
    // So bright is no lamp. That is no reason to leave the plug off.
    let slip = kitchen("brightness_pct", json!(400));
    let answer = call(&home, "homeassistant.turn_on", slip).await;
    let said = answer.err().map(|error| error.to_string());
    let refused = "service validation error: light.turn_on takes 0 to 100 for `brightness_pct`";
    assert_eq!(said.as_deref(), Some(refused));
    assert!(lamp.try_recv().is_err());
    assert_eq!(plug.try_recv()?, Command::ON);
    Ok(())
}

/// Three steps for a room, in each of which is somebody who cannot do it. The
/// next step has its turn every time.
#[tokio::test]
async fn a_rule_goes_on_behind_what_is_only_found_and_cannot_do_it() -> TestResult {
    let (_scratch, home) = room("bedroom")?;
    let looks = json!({ "supported_features": climate::TARGET_TEMPERATURE_RANGE, "min_temp": 18 });
    let (_, mut cooler) = add(&home, "climate.cooler", "off", &looks)?;
    let looks = json!({ "supported_features": fan::TURN_ON | fan::SET_SPEED });
    let (_, mut hood) = add(&home, "fan.ceiling", "off", &looks)?;
    let (_, mut plug) = add(&home, "switch.radio", "on", &json!({}))?;
    let (_, mut lamp) = add(&home, "light.bed", "on", &json!({}))?;
    let text = r#"
- id: night
  triggers:
    - trigger: state
      entity_id: switch.radio
      to: "off"
  actions:
    - action: climate.set_temperature
      target:
        area_id: bedroom
      data:
        temperature: 16
    - action: fan.turn_on
      target:
        area_id: bedroom
      data:
        preset_mode: night
    - action: homeassistant.turn_off
      target:
        area_id: bedroom
      data:
        transition: 3
"#;
    let file = rules::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    home.report("switch.radio", "off", Attributes::new())?;
    has_run(&home, "night", 1).await?;
    assert_eq!(lamp.try_recv()?, Command::OFF);
    assert_eq!(plug.try_recv()?, Command::OFF);
    assert!(cooler.try_recv().is_err() && hood.try_recv().is_err());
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
        (
            json!({ "entity_id": "all", "area_id": 5 }),
            "an id or a list of ids for `area_id`",
        ),
        // Whom it leaves out does not say whom it is for.
        (
            json!({ "exclude": { "entity_id": "light.door" } }),
            "whom it is for",
        ),
        (
            json!({ "area_id": "hall", "exclude": "light.door" }),
            "takes an `entity_id`, an `area_id` or a `device_id` in `exclude`",
        ),
        (
            json!({ "area_id": "hall", "exclude": null }),
            "takes an `entity_id`, an `area_id` or a `device_id` in `exclude`",
        ),
        (
            json!({ "area_id": "hall", "exclude": { "entity": "light.door" } }),
            "does not take `entity` in `exclude`",
        ),
        (
            json!({ "area_id": "hall", "exclude": { "exclude": {} } }),
            "does not take `exclude` in `exclude`",
        ),
        (
            json!({ "area_id": "hall", "exclude": { "entity_id": "all" } }),
            "cannot leave out \"all\", which is no entity id",
        ),
        (
            json!({ "area_id": "hall", "exclude": { "area_id": [5] } }),
            "an id or a list of ids for `area_id`",
        ),
        (
            json!({ "area_id": "hall", "exclude": { "label_id": "old" } }),
            "cannot leave out a `label_id`: your home has no labels yet",
        ),
    ] {
        let is_for_nobody = ["area_id", "device_id", "entity_id", "floor_id"]
            .iter()
            .all(|name| target.get(name).is_none());
        for service in ["light.turn_on", "cover.open_cover", "homeassistant.turn_on"] {
            // This one says it in the log.
            if service == "homeassistant.turn_on" && is_for_nobody {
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
    // Whoever leaves out a room or a device leaves out what is set up there.
    for but in [json!({"area_id": "kitchen"}), json!({ "device_id": board })] {
        let target = json!({"entity_id": "all", "exclude": but});
        let asked = house.call("switch.turn_off", target.clone()).await?;
        assert_eq!(asked, [""; 0], "{target}");
    }

    // It is one also when nobody can reach it from the beginning on.
    let mut away = entity("switch", "away", "Away");
    away.device = Some(device("board"));
    let away = house.home.add_unavailable_setting(away, None)?;
    let away = away.id().ok_or("no id")?;
    assert!(house.home.states().is_state(&away, "unavailable"));
    let entry = house.home.entities().get(&away).ok_or("no entry")?;
    assert_eq!(entry.entity_category, Some(EntityCategory::Config));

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

// SPDX-License-Identifier: Apache-2.0
//! Names and rooms, as a person gives them.

use crate::support::{Scratch, TestError, TestResult, attributes, device, entity};
use cave_home_hub::{DeviceInfo, FILE_NAME, Refused};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[test]
fn the_name_a_person_gives_wins_over_the_one_of_the_device() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("light", "1", "Tasmota"), None)?;
    home.report(&id, "on", attributes([("brightness", json!(9))]))?;

    home.entities().rename(&id, Some(" Reading lamp "))?;
    // At once, and nothing else about the state changes.
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.name(), "Reading lamp");
    assert_eq!(state.state, "on");
    assert_eq!(state.attributes["brightness"], json!(9));
    // The id stays: automations go by it.
    assert_eq!(state.entity_id, "light.tasmota");

    // Whatever the device is called later, and in every state.
    home.add_entity(entity("light", "1", "Tasmota 2"), None)?;
    home.set_available(&id, false)?;
    assert_eq!(
        home.states().get(&id).ok_or("no state")?.name(),
        "Reading lamp"
    );
    // Without a name of its own it has that of the device again.
    for none in [None, Some(""), Some("  ")] {
        home.entities().rename(&id, Some("Lamp"))?;
        home.entities().rename(&id, none)?;
        assert_eq!(
            home.states().get(&id).ok_or("no state")?.name(),
            "Tasmota 2"
        );
    }
    Ok(())
}

/// By the name it is shown by, however somebody has written it. The id is what
/// a rule names a room by, and is another one as soon as the room is renamed.
#[test]
fn a_room_is_found_by_its_name() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id_of = |name: &str| home.areas().by_name(name).map(|room| room.id);
    assert_eq!(id_of("Living room"), None);
    let living_room = home.areas().create("Living room")?;
    home.areas().create("Büro")?;
    for name in ["Living room", "living ROOM", " Living room ", "Livingroom"] {
        assert_eq!(id_of(name).as_deref(), Some("living_room"), "{name}");
    }
    assert_eq!(id_of("BÜRO").as_deref(), Some("buro"));
    for other in ["", "Buro", "Living_room", "Kitchen"] {
        assert_eq!(id_of(other), None, "{other}");
    }
    home.areas().rename(&living_room.id, "Library")?;
    assert_eq!(id_of("Living room"), None);
    assert_eq!(id_of("library"), Some(living_room.id));
    Ok(())
}

/// What a family says as well. They are for whoever is asked for a room in
/// words, and survive a restart; by its name a room is found as before.
#[tokio::test]
async fn a_room_has_other_names_after_a_restart_as_well() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let file = || std::fs::read_to_string(scratch.path().join(FILE_NAME));
    let version = || -> Result<Value, TestError> {
        Ok(serde_json::from_str::<Value>(&file()?)?["version"].clone())
    };
    let living_room = home.areas().create("Living room")?;
    let named = home
        .areas()
        .set_other_names(&living_room.id, [" Lounge ", "", "Den", "Lounge", "  "])?;
    let expected = ["Den", "Lounge"].map(str::to_owned);
    assert_eq!(named.aliases, BTreeSet::from(expected.clone()));
    assert_eq!(home.areas().by_name("Lounge"), None);
    home.stop().await?;
    // A program from before would lose them, so it is not to write this file.
    assert_eq!(version()?, json!(3));

    let home = scratch.home()?;
    let read = home.areas().get(&living_room.id).ok_or("no room")?;
    assert_eq!(read.aliases, BTreeSet::from(expected));
    home.areas().rename(&living_room.id, "Salon")?;
    let read = home.areas().get(&living_room.id).ok_or("no room")?;
    assert_eq!(
        read.aliases.len(),
        2,
        "another name for the room leaves them"
    );
    home.areas().set_other_names(&living_room.id, [])?;
    home.stop().await?;
    assert_eq!(version()?, json!(1));

    let home = scratch.home()?;
    let refused = home.areas().set_other_names("ghost", ["Den"]);
    assert_eq!(refused, Err(Refused::NoRoom("ghost".to_owned())));
    home.stop().await?;
    Ok(())
}

#[test]
fn a_device_has_a_name_and_a_room() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut lamp = entity("light", "1", "Lamp");
    lamp.device = Some(device("lamp"));
    home.add_entity(lamp, None)?;
    let id = home.devices().list()[0].id.clone();
    let kitchen = home.areas().create("Kitchen")?;

    assert_eq!(
        home.devices().rename(&id, Some("Table"))?.display_name(),
        Some("Table")
    );
    assert_eq!(
        home.devices()
            .set_area(&id, Some(&kitchen.id))?
            .area_id
            .as_ref(),
        Some(&kitchen.id)
    );
    let device = home.devices().get(&id).ok_or("no device")?;
    assert_eq!(device.display_name(), Some("Table"));
    assert_eq!(device.area_id, Some(kitchen.id));
    assert_eq!(home.devices().set_area(&id, None)?.area_id, None);
    assert_eq!(home.devices().rename(&id, None)?.name_by_user, None);
    Ok(())
}

/// An entity without a room of its own is where its device is (Home
/// Assistant, `helpers/target.py`).
#[test]
fn an_entity_is_in_its_own_room_or_in_that_of_its_device() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut lamp = entity("light", "1", "Lamp");
    lamp.device = Some(device("lamp"));
    let id = home.add_entity(lamp, None)?;
    let device_id = home.devices().list()[0].id.clone();
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;

    assert_eq!(home.entities().area_of(&id), None);
    home.devices().set_area(&device_id, Some(&kitchen.id))?;
    assert_eq!(home.entities().area_of(&id), Some(kitchen.clone()));
    home.entities().set_area(&id, Some(&hall.id))?;
    assert_eq!(home.entities().area_of(&id), Some(hall));
    home.entities().set_area(&id, None)?;
    assert_eq!(home.entities().area_of(&id), Some(kitchen));
    assert_eq!(home.entities().area_of("light.ghost"), None);
    Ok(())
}

#[test]
fn a_room_that_is_removed_leaves_its_things_without_one() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut lamp = entity("light", "1", "Lamp");
    lamp.device = Some(device("lamp"));
    let lamp = home.add_entity(lamp, None)?;
    let radio = home.add_entity(entity("switch", "2", "Radio"), None)?;
    let clock = home.add_entity(entity("switch", "3", "Clock"), None)?;
    let device_id = home.devices().list()[0].id.clone();
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;
    home.devices().set_area(&device_id, Some(&kitchen.id))?;
    home.entities().set_area(&radio, Some(&kitchen.id))?;
    home.entities().set_area(&clock, Some(&hall.id))?;

    home.areas().remove(&kitchen.id)?;
    assert_eq!(home.areas().list(), std::slice::from_ref(&hall));
    assert_eq!(
        home.devices().get(&device_id).ok_or("no device")?.area_id,
        None
    );
    assert_eq!(home.entities().get(&radio).ok_or("no radio")?.area_id, None);
    assert_eq!(home.entities().area_of(&lamp), None);
    assert_eq!(home.entities().area_of(&clock), Some(hall));
    assert_eq!(
        home.areas().remove(&kitchen.id),
        Err(Refused::NoRoom(kitchen.id))
    );
    Ok(())
}

#[test]
fn rooms_are_renamed_and_keep_their_id() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let room = home.areas().create("Dining room")?;
    assert_eq!(room.id, "dining_room");
    let renamed = home.areas().rename(&room.id, "Library")?;
    assert_eq!(
        (renamed.id.as_str(), renamed.name.as_str()),
        ("dining_room", "Library")
    );
    assert_eq!(home.areas().get(&room.id), Some(renamed));

    // No two rooms have one name, however it is written.
    let taken = Err(Refused::RoomExists("library".to_owned()));
    assert_eq!(home.areas().create("library"), taken);
    let hall = home.areas().create("Hall")?;
    assert_eq!(home.areas().rename(&hall.id, "library"), taken);
    assert_eq!(home.areas().create(" "), Err(Refused::RoomWithoutName));
    assert_eq!(
        home.areas().rename(&hall.id, ""),
        Err(Refused::RoomWithoutName)
    );
    let cellar = || "cellar".to_owned();
    assert_eq!(
        home.areas().rename("cellar", "Cellar"),
        Err(Refused::NoRoom(cellar()))
    );
    Ok(())
}

#[tokio::test]
async fn a_room_has_a_name_in_any_alphabet() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for (name, id) in [
        ("Çocuk odası", "cocuk_odasi"),
        ("Кухня", "kukhnia"),
        ("Küche 2", "kuche_2"),
    ] {
        assert_eq!(home.areas().create(name)?.id, id);
    }
    // Without its marks it is another name with the same id.
    let without = home.areas().create("Cocuk Odasi")?;
    assert_eq!(without.id, "cocuk_odasi_2");
    // A picture is no name.
    assert_eq!(home.areas().create("🛁"), Err(Refused::RoomWithoutName));
    home.stop().await?;

    let home = scratch.home()?;
    let rooms: Vec<_> = home.areas().list().into_iter().map(|r| r.name).collect();
    assert_eq!(rooms, ["Çocuk odası", "Cocuk Odasi", "Küche 2", "Кухня"]);
    home.stop().await?;
    Ok(())
}

/// `1. Kat` is one flight up, `-1. Kat` is below the ground.
#[tokio::test]
async fn rooms_whose_names_differ_in_a_sign_are_two() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let up = home.areas().create("1. Kat")?;
    let down = home.areas().create("-1. Kat")?;
    assert_eq!((up.id.as_str(), down.id.as_str()), ("1_kat", "1_kat_2"));
    // A device that suggests one of them is in that one.
    let mut pump = entity("switch", "1", "Pump");
    pump.device = Some(DeviceInfo {
        suggested_area: Some("-1. Kat".to_owned()),
        ..device("pump")
    });
    let pump = home.add_entity(pump, None)?;
    assert_eq!(home.entities().area_of(&pump), Some(down.clone()));
    home.stop().await?;

    let home = scratch.home()?;
    assert_eq!(home.areas().list(), [up, down.clone()]);
    assert_eq!(home.entities().area_of(&pump), Some(down));
    Ok(())
}

#[test]
fn there_is_no_name_and_no_room_for_what_is_not_there() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut lamp = entity("light", "1", "Lamp");
    lamp.device = Some(device("lamp"));
    let lamp = home.add_entity(lamp, None)?;
    let device_id = home.devices().list()[0].id.clone();

    let cellar = || Refused::NoRoom("cellar".to_owned());
    assert_eq!(
        home.entities().set_area(&lamp, Some("cellar")),
        Err(cellar())
    );
    assert_eq!(
        home.devices().set_area(&device_id, Some("cellar")),
        Err(cellar())
    );
    let ghost = || Refused::NoEntity("light.ghost".to_owned());
    assert_eq!(home.entities().rename("light.ghost", None), Err(ghost()));
    assert_eq!(home.entities().set_area("light.ghost", None), Err(ghost()));
    let nothing = || Refused::NoDevice("nothing".to_owned());
    assert_eq!(home.devices().rename("nothing", None), Err(nothing()));
    assert_eq!(home.devices().set_area("nothing", None), Err(nothing()));
    Ok(())
}

/// Home Assistant takes up the room a device suggests when the device is new,
/// and not again (`helpers/device_registry.py`).
#[test]
fn a_new_device_goes_to_the_room_it_suggests() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let kitchen = home.areas().create("Kitchen")?;
    let mut lamp = entity("light", "1", "Lamp");
    let mut info = device("lamp");
    info.suggested_area = Some("kitchen".to_owned());
    lamp.device = Some(info.clone());
    let mut radio = entity("switch", "2", "Radio");
    info = device("radio");
    info.suggested_area = Some("Hall".to_owned());
    radio.device = Some(info);
    let mut clock = entity("switch", "3", "Clock");
    info = device("clock");
    info.suggested_area = Some("  ".to_owned());
    clock.device = Some(info);

    let id = home.add_entity(lamp.clone(), None)?;
    assert_eq!(home.entities().area_of(&id), Some(kitchen));
    // A room that is not there yet is made.
    let radio = home.add_entity(radio, None)?;
    let hall = home.areas().get("hall").ok_or("no hall")?;
    assert_eq!(home.entities().area_of(&radio), Some(hall));
    let clock = home.add_entity(clock, None)?;
    assert_eq!(home.entities().area_of(&clock), None);

    // A person has taken it out of there.
    let device_id = home
        .entities()
        .get(&id)
        .and_then(|entity| entity.device_id)
        .ok_or("no device")?;
    home.devices().set_area(&device_id, None)?;
    home.add_entity(lamp, None)?;
    assert_eq!(home.entities().area_of(&id), None);
    Ok(())
}

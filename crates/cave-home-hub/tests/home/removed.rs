// SPDX-License-Identifier: Apache-2.0
//! What has been taken out of the home, and what it is when it is back.
//!
//! A lamp can be without its light for one connection: while its software is
//! renewed, or when somebody sets it up as something else for a moment. Its
//! adapter takes the light out then, and a minute later it is there again. The
//! rules of the home name it by its entity id.

use crate::support::{Scratch, TestError, TestResult, device, entity};
use cave_home_hub::{
    AreaEntry, DeviceEntry, DeviceInfo, FILE_NAME, Home, NewEntity, OwnEntity, Refused,
    RegistryEntry,
};
use std::fs;

/// The only light of a lamp, which calls itself `name`.
fn lamp(name: &str) -> NewEntity {
    NewEntity {
        device: Some(DeviceInfo {
            name: Some(name.to_owned()),
            ..device("lamp")
        }),
        ..entity("light", "lamp-1", name)
    }
}

/// What the home knows of `one` and of its device.
fn known(home: &Home, one: &OwnEntity) -> Result<(RegistryEntry, DeviceEntry), TestError> {
    let id = one.id().ok_or("it is not there")?;
    let entity = home.entities().get(&id).ok_or("no entity")?;
    let device = entity.device_id.as_ref().ok_or("it has no device")?;
    let device = home.devices().get(device).ok_or("no device")?;
    Ok((entity, device))
}

/// The lamp is in the home. A person calls its light `Ceiling`, which is in the
/// hall, and the lamp `Big lamp`, which is in the kitchen.
fn named(home: &Home, kitchen: &AreaEntry, hall: &AreaEntry) -> Result<OwnEntity, TestError> {
    let light = home.add(lamp("Lamp"), None)?;
    let (entity, device) = known(home, &light)?;
    let (id, device_id) = (entity.entity_id, device.id);
    assert_eq!(id, "light.lamp");
    home.entities().rename(&id, Some("Ceiling"))?;
    home.entities().set_area(&id, Some(&hall.id))?;
    home.devices().rename(&device_id, Some("Big lamp"))?;
    home.devices().set_area(&device_id, Some(&kitchen.id))?;
    Ok(light)
}

#[tokio::test]
async fn what_its_adapter_has_taken_out_comes_back_as_it_was() -> TestResult {
    for is_restarted in [false, true] {
        let scratch = Scratch::new()?;
        let mut home = scratch.home()?;
        let kitchen = home.areas().create("Kitchen")?;
        let hall = home.areas().create("Hall")?;
        let light = named(&home, &kitchen, &hall)?;
        // The lamp calls itself something else by now. Its id is as it was.
        home.add(lamp("Reading lamp"), None)?;
        light.remove()?;
        for _ in 0..=usize::from(is_restarted) {
            assert_eq!(home.entities().list(), []);
            assert_eq!(home.devices().list(), []);
            assert!(home.states().get("light.lamp").is_none());
            if is_restarted {
                home.stop().await?;
                home = scratch.home()?;
            }
        }

        let light = home.add(lamp("Reading lamp"), None)?;
        let (entity, device) = known(&home, &light)?;
        assert_eq!(entity.entity_id, "light.lamp", "restarted: {is_restarted}");
        assert_eq!(entity.name.as_deref(), Some("Ceiling"));
        assert_eq!(entity.area_id, Some(hall.id));
        assert_eq!(device.name.as_deref(), Some("Reading lamp"));
        assert_eq!(device.name_by_user.as_deref(), Some("Big lamp"));
        assert_eq!(device.area_id, Some(kitchen.id));
        let state = home.states().get("light.lamp").ok_or("no state")?;
        assert_eq!((&*state.state, &*state.name()), ("unknown", "Ceiling"));
    }
    Ok(())
}

/// Whoever wants it out of the home does not want to find it there again. It is
/// also the way to an id that goes with the name of today.
#[tokio::test]
async fn what_a_person_has_removed_is_gone_for_good() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;
    named(&home, &kitchen, &hall)?;
    home.remove_entity("light.lamp")?;
    home.stop().await?;
    let written = fs::read_to_string(scratch.path().join(FILE_NAME))?;
    for word in ["lamp", "Ceiling"] {
        assert!(!written.contains(word), "{written}");
    }

    let home = scratch.home()?;
    let light = home.add(lamp("Reading lamp"), None)?;
    let (entity, device) = known(&home, &light)?;
    assert_eq!(entity.entity_id, "light.reading_lamp");
    assert_eq!((entity.name, entity.area_id), (None, None));
    assert_eq!((device.name_by_user, device.area_id), (None, None));
    Ok(())
}

/// A bridge may give the number of a lamp that has left it to the next one, and
/// its adapter knows that: the next one is not to have the name, the room and the
/// rules of the first.
#[test]
fn what_an_adapter_has_the_home_forget_is_gone_for_good() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;
    let light = named(&home, &kitchen, &hall)?;
    light.forget()?;
    assert_eq!(home.entities().list(), []);
    assert_eq!(home.devices().list(), []);
    let gone = Refused::Removed("light.lamp".to_owned());
    assert_eq!(light.forget(), Err(gone));

    let next = home.add(lamp("Reading lamp"), None)?;
    let (entity, device) = known(&home, &next)?;
    assert_eq!(entity.entity_id, "light.reading_lamp");
    assert_eq!((entity.name, entity.area_id), (None, None));
    assert_eq!((device.name_by_user, device.area_id), (None, None));
    Ok(())
}

/// An adapter that has rooms of its own for its things asks for that: where a
/// person has put something in the home, it stays.
#[tokio::test]
async fn an_adapter_can_ask_what_is_remembered() -> TestResult {
    let scratch = Scratch::new()?;
    let mut home = scratch.home()?;
    let is_remembered = |home: &Home| {
        let of = |platform, domain, unique_id| home.remembers(platform, domain, unique_id);
        assert!(!of("other", "light", "lamp-1"));
        assert!(!of("test", "switch", "lamp-1"));
        assert!(!of("test", "light", "lamp-2"));
        of("test", "light", "lamp-1")
    };
    assert!(!is_remembered(&home));
    let light = home.add(lamp("Lamp"), None)?;
    assert!(!is_remembered(&home), "it is there");
    light.remove()?;
    assert!(is_remembered(&home));
    home.stop().await?;
    home = scratch.home()?;
    assert!(is_remembered(&home));
    let light = home.add(lamp("Lamp"), None)?;
    assert!(!is_remembered(&home), "it is there again");
    light.forget()?;
    assert!(!is_remembered(&home));
    Ok(())
}

/// Something else has its entity id by then, and keeps it.
#[test]
fn an_id_that_is_taken_is_not_given_back() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let light = home.add(entity("light", "1", "Lamp"), None)?;
    home.entities().rename("light.lamp", Some("Ceiling"))?;
    light.remove()?;
    let other = home.add(entity("light", "2", "Lamp"), None)?;
    assert_eq!(other.id().as_deref(), Some("light.lamp"));

    let light = home.add(entity("light", "1", "Desk"), None)?;
    assert_eq!(light.id().as_deref(), Some("light.desk"));
    let entry = home.entities().get("light.desk").ok_or("no entity")?;
    assert_eq!(entry.name.as_deref(), Some("Ceiling"));
    assert_eq!(other.id().as_deref(), Some("light.lamp"));
    Ok(())
}

/// A lamp that a person sets up as a switch is another thing, and is the light
/// it was when it is one again.
#[test]
fn a_light_and_a_switch_of_one_lamp_are_remembered_apart() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let light = home.add(entity("light", "1", "Lamp"), None)?;
    light.remove()?;
    let switch = home.add(entity("switch", "1", "Desk"), None)?;
    assert_eq!(switch.id().as_deref(), Some("switch.desk"));
    switch.remove()?;
    let light = home.add(entity("light", "1", "Shelf"), None)?;
    let switch = home.add(entity("switch", "1", "Shelf"), None)?;
    assert_eq!(light.id().as_deref(), Some("light.lamp"));
    assert_eq!(switch.id().as_deref(), Some("switch.desk"));
    Ok(())
}

/// The same thing of another platform is another one.
#[test]
fn what_another_adapter_adds_is_not_taken_for_what_is_remembered() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    home.add(entity("light", "1", "Lamp"), None)?.remove()?;
    let other = NewEntity {
        platform: "other".to_owned(),
        ..entity("light", "1", "Desk")
    };
    assert_eq!(home.add(other, None)?.id().as_deref(), Some("light.desk"));
    let light = home.add(entity("light", "1", "Desk"), None)?;
    assert_eq!(light.id().as_deref(), Some("light.lamp"));
    Ok(())
}

/// As in Home Assistant (`async_clear_area_id` of both registries, release
/// 2026.5.2): a room of the same name later is another room.
#[tokio::test]
async fn a_room_that_was_removed_meanwhile_does_not_come_back() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;
    named(&home, &kitchen, &hall)?.remove()?;
    for room in [&kitchen, &hall] {
        home.areas().remove(&room.id)?;
        assert_eq!(home.areas().create(&room.name)?.id, room.id);
    }
    home.stop().await?;

    let home = scratch.home()?;
    let light = home.add(lamp("Lamp"), None)?;
    let (entity, device) = known(&home, &light)?;
    assert_eq!(entity.name.as_deref(), Some("Ceiling"));
    assert_eq!(device.name_by_user.as_deref(), Some("Big lamp"));
    assert_eq!((entity.area_id, device.area_id), (None, None));
    Ok(())
}

/// A person has taken the device out of the room its adapter suggests, and it
/// stays out of it. A room that is gone is not made for it again.
#[test]
fn a_device_that_is_back_is_not_put_where_its_adapter_suggests() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut suggesting = lamp("Lamp");
    if let Some(device) = &mut suggesting.device {
        device.suggested_area = Some("Hall".to_owned());
    }
    let light = home.add(suggesting.clone(), None)?;
    let (_, device) = known(&home, &light)?;
    assert_eq!(device.area_id.as_deref(), Some("hall"));
    home.devices().set_area(&device.id, None)?;
    light.remove()?;
    home.areas().remove("hall")?;
    let light = home.add(suggesting, None)?;
    assert_eq!(known(&home, &light)?.1.area_id, None);
    assert_eq!(home.areas().list(), []);
    Ok(())
}

/// Its adapter knows a device by one thing at a time: what tells it from others
/// of its platform, or its address, which another platform knows as well.
#[test]
fn a_device_is_known_again_by_any_of_its_identities() -> TestResult {
    let mac = ("mac".to_owned(), "00:00:5e:00:53:01".to_owned());
    let by_both = DeviceInfo {
        connections: vec![mac.clone()],
        ..device("lamp")
    };
    let by_address = DeviceInfo {
        connections: vec![mac],
        ..DeviceInfo::default()
    };
    for known_by in [device("lamp"), by_address] {
        let scratch = Scratch::new()?;
        let home = scratch.home()?;
        let with = |device: &DeviceInfo| NewEntity {
            device: Some(device.clone()),
            ..lamp("Lamp")
        };
        let light = home.add(with(&by_both), None)?;
        let (_, device) = known(&home, &light)?;
        home.devices().rename(&device.id, Some("Big lamp"))?;
        light.remove()?;
        let light = home.add(with(&known_by), None)?;
        let (_, device) = known(&home, &light)?;
        assert_eq!(device.name_by_user.as_deref(), Some("Big lamp"));
    }
    Ok(())
}

/// One light of a lamp goes and the other one stays, and with it the lamp.
#[test]
fn a_device_that_has_stayed_is_as_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let second = NewEntity {
        unique_id: "lamp-2".to_owned(),
        ..lamp("Second")
    };
    let light = home.add(lamp("Lamp"), None)?;
    let second = home.add(second, None)?;
    let (_, device) = known(&home, &light)?;
    home.devices().rename(&device.id, Some("Big lamp"))?;
    light.remove()?;
    home.devices().rename(&device.id, Some("Small lamp"))?;
    let light = home.add(lamp("Desk"), None)?;
    assert_eq!(light.id().as_deref(), Some("light.lamp"));
    let (_, again) = known(&home, &light)?;
    assert_eq!(again.name_by_user.as_deref(), Some("Small lamp"));
    assert_eq!(again.id, known(&home, &second)?.1.id);
    Ok(())
}

/// There is an end to what a home remembers. What was taken out first goes
/// first.
#[test]
fn the_latest_thousand_are_remembered() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let numbered = |number: usize, name: &str| NewEntity {
        device: Some(device(&number.to_string())),
        ..entity("light", &number.to_string(), name)
    };
    for number in 0..=1000 {
        let light = home.add(numbered(number, &format!("Lamp {number}")), None)?;
        let (_, device) = known(&home, &light)?;
        home.devices().rename(&device.id, Some("Big lamp"))?;
        light.remove()?;
    }
    let forgotten = home.add(numbered(0, "Desk"), None)?;
    let remembered = home.add(numbered(1, "Shelf"), None)?;
    assert_eq!(forgotten.id().as_deref(), Some("light.desk"));
    assert_eq!(remembered.id().as_deref(), Some("light.lamp_1"));
    let name = |one: &OwnEntity| known(&home, one).map(|(_, device)| device.name_by_user);
    assert_eq!(name(&forgotten)?, None);
    assert_eq!(name(&remembered)?.as_deref(), Some("Big lamp"));
    Ok(())
}

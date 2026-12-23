// SPDX-License-Identifier: Apache-2.0
//! Entities, as the adapter of a device family adds them, and their states.

use crate::support::{Scratch, TestResult, attributes, device, entity};
use cave_home_hub::{Attributes, Event, NewEntity, Refused};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::mpsc::channel;

#[test]
fn an_entity_is_unknown_until_its_device_reports() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("light", "1", "Reading lamp"), None)?;
    assert_eq!(id, "light.reading_lamp");
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "unknown");
    assert_eq!(
        state.attributes,
        attributes([("friendly_name", json!("Reading lamp"))])
    );

    home.report(&id, "on", attributes([("brightness", json!(120))]))?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "on");
    let expected = [
        ("brightness", json!(120)),
        ("friendly_name", json!("Reading lamp")),
    ];
    assert_eq!(state.attributes, attributes(expected));

    // A report has all of the attributes: what it leaves out is gone.
    home.report(&id, "off", Attributes::new())?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "off");
    assert_eq!(
        state.attributes,
        attributes([("friendly_name", json!("Reading lamp"))])
    );
    Ok(())
}

#[test]
fn an_entity_that_is_not_available_shows_no_state_until_the_next_report() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("light", "1", "Lamp"), None)?;
    home.report(&id, "on", attributes([("brightness", json!(120))]))?;

    home.set_available(&id, false)?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "unavailable");
    // The name stays, what the lamp said does not.
    assert_eq!(
        state.attributes,
        attributes([("friendly_name", json!("Lamp"))])
    );

    // It is back, and may have been switched at the wall in the meantime.
    home.set_available(&id, true)?;
    assert!(home.states().is_state(&id, "unknown"));
    home.report(&id, "off", Attributes::new())?;
    assert!(home.states().is_state(&id, "off"));

    // It is there already: nothing changes.
    home.set_available(&id, true)?;
    assert!(home.states().is_state(&id, "off"));
    Ok(())
}

#[test]
fn a_report_says_that_the_device_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("light", "1", "Lamp"), None)?;
    home.set_available(&id, false)?;
    home.report(&id, "on", Attributes::new())?;
    assert!(home.states().is_state(&id, "on"));
    Ok(())
}

/// More than 255 characters: `StateMachine.async_set_internal`, `core.py`,
/// release 2026.5.2.
#[test]
fn a_state_that_is_too_long_is_unknown() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("sensor", "1", "Notes"), None)?;
    home.report(&id, &"x".repeat(255), Attributes::new())?;
    assert!(home.states().is_state(&id, &"x".repeat(255)));
    home.report(&id, &"x".repeat(256), Attributes::new())?;
    assert!(home.states().is_state(&id, "unknown"));
    Ok(())
}

#[test]
fn an_entity_keeps_its_id() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("light", "1", "Lamp"), None)?;
    home.report(&id, "on", Attributes::new())?;

    // Added again, under another name: the same one, and it is still on.
    assert_eq!(home.add_entity(entity("light", "1", "Ceiling"), None)?, id);
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "on");
    assert_eq!(state.name(), "Ceiling");
    assert_eq!(home.entities().list().len(), 1);
    Ok(())
}

#[test]
fn entities_are_told_apart_by_platform_domain_and_unique_id() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let one = entity("light", "1", "Lamp");
    let other_platform = NewEntity {
        platform: "other".to_owned(),
        ..one.clone()
    };
    assert_eq!(home.add_entity(one, None)?, "light.lamp");
    // The name is taken, the entity is another one.
    assert_eq!(home.add_entity(other_platform, None)?, "light.lamp_2");
    assert_eq!(
        home.add_entity(entity("light", "2", "Lamp"), None)?,
        "light.lamp_3"
    );
    assert_eq!(
        home.add_entity(entity("switch", "1", "Lamp"), None)?,
        "switch.lamp"
    );

    let ids: Vec<String> = home
        .entities()
        .list()
        .into_iter()
        .map(|entity| entity.entity_id)
        .collect();
    assert_eq!(
        ids,
        ["light.lamp", "light.lamp_2", "light.lamp_3", "switch.lamp"]
    );
    // The states are in the same order, all of them or those of one domain.
    let ids = |domain| -> Vec<String> {
        let states = home.states().all(domain).into_iter();
        states.map(|state| state.entity_id).collect()
    };
    assert_eq!(
        ids(None),
        ["light.lamp", "light.lamp_2", "light.lamp_3", "switch.lamp"]
    );
    assert_eq!(ids(Some("switch")), ["switch.lamp"]);
    Ok(())
}

/// As in Home Assistant: the id is the name in small ASCII letters, whatever
/// alphabet the name is in (`util/__init__.py`, `slugify`), and without a name
/// it comes from the platform and the unique id (`helpers/entity_registry.py`,
/// release 2026.5.2).
#[test]
fn every_name_gives_an_id_and_so_does_none() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for (unique_id, name, id) in [
        ("1", "Çalışma lambası", "light.calisma_lambasi"),
        ("2", "Küchenlampe", "light.kuchenlampe"),
        ("3", "Лампа", "light.lampa"),
        ("4", "  ", "light.test_4"),
        ("2C3AE8", "💡", "light.test_2c3ae8"),
    ] {
        assert_eq!(home.add_entity(entity("light", unique_id, name), None)?, id);
    }
    let state = home.states().get("light.lampa").ok_or("no state")?;
    assert_eq!(state.name(), "Лампа");
    // Nothing to make an id from at all.
    let nothing = NewEntity {
        platform: "🧪".to_owned(),
        ..entity("light", "🔑", "💡")
    };
    assert_eq!(home.add_entity(nothing, None)?, "light.unknown");
    Ok(())
}

#[test]
fn the_name_of_an_entity_is_the_homes_and_not_an_attribute_of_the_device() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("light", "1", "Lamp"), None)?;
    home.report(&id, "on", attributes([("friendly_name", json!("Tasmota"))]))?;
    assert_eq!(home.states().get(&id).ok_or("no state")?.name(), "Lamp");
    Ok(())
}

#[test]
fn the_entities_of_one_device_share_it() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut plug = device("plug");
    plug.name = Some("Plug".to_owned());
    plug.model = Some("Two outlets".to_owned());
    let mut left = entity("switch", "plug-1", "Left");
    left.device = Some(plug.clone());
    let mut right = entity("switch", "plug-2", "Right");
    plug.sw_version = Some("2.0".to_owned());
    right.device = Some(plug);

    let left = home.add_entity(left, None)?;
    let right = home.add_entity(right, None)?;
    let devices = home.devices().list();
    assert_eq!(devices.len(), 1, "{devices:#?}");
    // What has become known since is added.
    assert_eq!(devices[0].name.as_deref(), Some("Plug"));
    assert_eq!(devices[0].model.as_deref(), Some("Two outlets"));
    assert_eq!(devices[0].sw_version.as_deref(), Some("2.0"));
    for id in [&left, &right] {
        let entry = home.entities().get(id).ok_or("not registered")?;
        assert_eq!(entry.device_id.as_ref(), Some(&devices[0].id));
    }
    Ok(())
}

#[test]
fn an_entity_moves_to_the_device_its_adapter_names() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut lamp = entity("light", "1", "Lamp");
    let id = home.add_entity(lamp.clone(), None)?;
    home.entities().rename(&id, Some("Reading lamp"))?;

    lamp.device = Some(device("old"));
    assert_eq!(home.add_entity(lamp.clone(), None)?, id);
    lamp.device = Some(device("new"));
    assert_eq!(home.add_entity(lamp.clone(), None)?, id);
    // The one it was with before has nothing left.
    let devices = home.devices().list();
    assert_eq!(devices.len(), 1, "{devices:#?}");
    let entry = home.entities().get(&id).ok_or("not registered")?;
    assert_eq!(entry.device_id.as_ref(), Some(&devices[0].id));
    assert_eq!(entry.name.as_deref(), Some("Reading lamp"));

    // An adapter that says nothing about a device takes none away.
    lamp.device = None;
    home.add_entity(lamp, None)?;
    assert_eq!(home.entities().get(&id), Some(entry));
    Ok(())
}

#[test]
fn a_removed_entity_leaves_nothing_behind() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut left = entity("switch", "plug-1", "Left");
    left.device = Some(device("plug"));
    let mut right = entity("switch", "plug-2", "Right");
    right.device = Some(device("plug"));
    let left = home.add_entity(left, None)?;
    let right = home.add_entity(right, None)?;

    home.remove_entity(&left)?;
    assert!(home.states().get(&left).is_none());
    assert!(home.entities().get(&left).is_none());
    assert_eq!(
        home.report(&left, "on", Attributes::new()),
        Err(Refused::NotAdded(left.clone()))
    );
    assert!(home.states().get(&left).is_none());
    // The device goes with the last of its entities.
    assert_eq!(home.devices().list().len(), 1);
    home.remove_entity(&right)?;
    assert_eq!(home.devices().list(), []);

    assert_eq!(home.remove_entity(&left), Err(Refused::NoEntity(left)));
    // Added again it is a new one.
    assert_eq!(
        home.add_entity(entity("switch", "plug-1", "Left"), None)?,
        "switch.left"
    );
    Ok(())
}

#[test]
fn what_is_no_entity_is_refused() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for domain in ["", "Light", "light.lamp", "li ght", "ışık"] {
        let refused = home.add_entity(entity(domain, "1", "Lamp"), None);
        assert_eq!(refused, Err(Refused::Domain(domain.to_owned())));
    }
    assert_eq!(
        home.add_entity(entity("light", "", "Lamp"), None),
        Err(Refused::EntityWithoutIdentity)
    );
    let nobodys = NewEntity {
        platform: String::new(),
        ..entity("light", "1", "Lamp")
    };
    assert_eq!(
        home.add_entity(nobodys, None),
        Err(Refused::EntityWithoutIdentity)
    );
    // A device that nothing tells from the others.
    let mut lamp = entity("light", "1", "Lamp");
    lamp.device = Some(cave_home_hub::DeviceInfo::default());
    assert_eq!(
        home.add_entity(lamp, None),
        Err(Refused::DeviceWithoutIdentity)
    );

    assert_eq!(home.entities().list(), []);
    assert_eq!(home.states().all(None).len(), 0);
    let ghost = || "light.ghost".to_owned();
    assert_eq!(
        home.report("light.ghost", "on", Attributes::new()),
        Err(Refused::NotAdded(ghost()))
    );
    assert_eq!(
        home.set_available("light.ghost", false),
        Err(Refused::NotAdded(ghost()))
    );
    Ok(())
}

/// A listener runs inside the call that reports, and may do everything the
/// home offers.
#[test]
fn a_listener_may_use_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = home.add_entity(entity("light", "1", "Lamp"), None)?;
    let copy = home.add_entity(entity("light", "2", "Copy"), None)?;
    let (sender, receiver) = channel();
    let (inside, watched, follower) = (home.clone(), lamp.clone(), copy.clone());
    let _listening = home.bus().async_listen_dyn(
        "state_changed",
        Arc::new(move |event: &Event| {
            let changed = event.data["entity_id"].as_str().unwrap_or_default();
            let state = event.data["new_state"]["state"]
                .as_str()
                .unwrap_or_default();
            if changed == watched {
                let _ = inside.report(&follower, state, Attributes::new());
                let _ = inside.entities().rename(&follower, Some("Follower"));
            }
            let _ = sender.send((changed.to_owned(), inside.entities().list().len()));
        }),
    );
    home.report(&lamp, "on", Attributes::new())?;
    assert!(home.states().is_state(&copy, "on"));
    assert_eq!(
        home.states().get(&copy).ok_or("no state")?.name(),
        "Follower"
    );
    assert_eq!(receiver.try_iter().count(), 3);
    Ok(())
}

/// Many threads report, rename and look at the same time: every entity has
/// the last state its own device has reported.
#[test]
fn no_report_is_lost_when_the_entity_is_renamed_at_the_same_time() -> TestResult {
    const ROUNDS: u32 = 500;
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let id = home.add_entity(entity("sensor", "1", "Meter"), None)?;
    std::thread::scope(|scope| -> TestResult {
        let renaming = scope.spawn(|| {
            (0..ROUNDS).try_for_each(|n| {
                home.entities()
                    .rename(&id, Some(&format!("Meter {n}")))
                    .map(drop)
            })
        });
        for n in 0..ROUNDS {
            home.report(&id, &n.to_string(), Attributes::new())?;
            assert!(
                home.states().is_state(&id, &n.to_string()),
                "report {n} is lost"
            );
        }
        renaming.join().map_err(|_| "the renaming ended early")??;
        Ok(())
    })?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, (ROUNDS - 1).to_string());
    assert_eq!(
        state.attributes["friendly_name"],
        Value::from(format!("Meter {}", ROUNDS - 1))
    );
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! Entities, as the adapter of a device family adds them, and their states.

use crate::support::{Scratch, TestResult, attributes, device, entity, notes};
use cave_home_hub::{Attributes, DeviceInfo, Event, NewEntity, OwnEntity, Refused};
use serde_json::{Value, json};
use std::collections::BTreeSet;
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

/// More than 255 characters: `StateMachine.async_set_internal`, `core.py`.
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
/// it comes from the platform and the unique id (`helpers/entity_registry.py`).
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

/// Two adapters know the same device, each by its address in the network, and
/// that can be written in many ways (`format_mac`, `helpers/device_registry.py`).
#[test]
fn an_address_is_one_however_an_adapter_writes_it() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let at = |kind: &str, address: &str| DeviceInfo {
        connections: vec![(kind.to_owned(), address.to_owned())],
        ..DeviceInfo::default()
    };
    let add = |number: usize, info: DeviceInfo| -> Result<Option<String>, Refused> {
        let mut one = entity("sensor", &number.to_string(), "Power");
        one.device = Some(info);
        let id = home.add_entity(one, None)?;
        Ok(home.entities().get(&id).and_then(|entity| entity.device_id))
    };
    let first = add(0, at("mac", "00:00:5e:00:53:01"))?;
    for (number, address) in [
        "00:00:5E:00:53:01",
        "00-00-5e-00-53-01",
        "0000.5E00.5301",
        "00005E005301",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(add(number + 1, at("mac", address))?, first, "{address}");
    }
    let known = home.devices().list();
    let known: Vec<_> = known.iter().map(|one| &one.connections).collect();
    let one = ("mac".to_owned(), "00:00:5e:00:53:01".to_owned());
    assert_eq!(known, [&[one].into()]);
    // One that nobody writes like this is compared as it is, and so is what is no
    // such address, or one of another kind.
    for (number, (kind, address)) in [
        ("mac", "00:00-5E:00-53:01"),
        ("mac", "00:00-5e:00-53:01"),
        ("mac", "00:00:5E:00:53"),
        ("mac", "0000-5E00-5301"),
        ("zigbee", "00005E005301"),
        ("zigbee", "00005e005301"),
    ]
    .into_iter()
    .enumerate()
    {
        add(number + 10, at(kind, address))?;
        assert_eq!(home.devices().list().len(), number + 2, "{address}");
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

/// The lamp `unique_id` of `platform`, and all of them are called the same.
fn lamp_of(platform: &str, unique_id: &str) -> NewEntity {
    NewEntity {
        platform: platform.to_owned(),
        ..entity("light", unique_id, "Lamp")
    }
}

/// Somebody removes a lamp, and another one gets its entity id: of another
/// adapter, or of the same one. Whoever has added the first one cannot switch
/// the second one by mistake.
#[test]
fn whoever_has_added_an_entity_speaks_for_that_one_and_no_other() -> TestResult {
    for other in [lamp_of("hue", "1"), lamp_of("mqtt", "2")] {
        let scratch = Scratch::new()?;
        let home = scratch.home()?;
        let first = home.add(lamp_of("mqtt", "1"), None)?;
        let id = first.id().ok_or("it is there")?;
        first.report("on", attributes([("brightness", json!(9))]))?;
        assert!(home.states().is_state(&id, "on"));
        home.remove_entity(&id)?;
        assert_eq!(first.id(), None);
        let gone = || Err(Refused::Removed("light.lamp".to_owned()));
        assert_eq!(first.report("on", Attributes::new()), gone());

        let second = home.add(other.clone(), None)?;
        assert_eq!(second.id(), Some(id.clone()), "the id is given again");
        second.report("off", Attributes::new())?;
        assert_eq!(first.id(), None);
        assert_eq!(first.report("on", Attributes::new()), gone());
        assert_eq!(first.set_available(false), gone());
        assert_eq!(first.remove(), gone());
        assert!(home.states().is_state(&id, "off"), "{other:?}");
        assert_eq!(second.id(), Some(id));

        // Added again it is the same thing, under an id of its own.
        let again = home.add(lamp_of("mqtt", "1"), None)?;
        assert_eq!(again.id().as_deref(), Some("light.lamp_2"));
        first.report("on", Attributes::new())?;
        assert!(home.states().is_state("light.lamp_2", "on"));
        assert!(home.states().is_state("light.lamp", "off"));
        first.remove()?;
        assert_eq!(again.id(), None);
    }
    Ok(())
}

#[tokio::test]
async fn an_adapter_says_everything_through_its_entity() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = home.add(lamp_of("mqtt", "1"), None)?;
    assert_eq!((lamp.domain(), lamp.unique_id()), ("light", "1"));
    let is = |state: &str| home.states().is_state("light.lamp", state);
    assert!(is("unknown"));
    lamp.report("on", Attributes::new())?;
    assert!(is("on"));
    lamp.set_available(false)?;
    assert!(is("unavailable"));
    // It is the same one for whoever adds it with a new name.
    let renamed = NewEntity {
        name: "Desk".to_owned(),
        ..lamp_of("mqtt", "1")
    };
    home.add(renamed, None)?.report("off", Attributes::new())?;
    assert!(is("off"));
    lamp.remove()?;
    assert!(home.states().get("light.lamp").is_none());
    assert_eq!(home.entities().list(), []);

    let lamp = home.add(lamp_of("mqtt", "1"), None)?;
    home.stop().await?;
    assert_eq!(lamp.report("on", Attributes::new()), Err(Refused::Stopped));
    assert_eq!(lamp.remove(), Err(Refused::Stopped));
    let refused = home.add(lamp_of("mqtt", "2"), None);
    assert_eq!(refused.err(), Some(Refused::Stopped));
    Ok(())
}

/// What an adapter had before the last start and does not find any more, it can
/// remove without adding it first.
#[tokio::test]
async fn an_adapter_finds_its_entities_from_before() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for new in [
        lamp_of("mqtt", "1"),
        lamp_of("hue", "1"),
        lamp_of("mqtt", "2"),
    ] {
        home.add(new, None)?;
    }
    home.entities().rename("light.lamp", Some("Reading lamp"))?;
    home.stop().await?;
    drop(home);
    let home = scratch.home()?;
    let ids = |own: &[OwnEntity]| -> Vec<String> {
        own.iter().map(|one| one.unique_id().to_owned()).collect()
    };
    let own = home.own_entities("mqtt");
    assert_eq!(ids(&own), ["1", "2"]);
    // It says nothing for one that it has not found again.
    let first = own.first().ok_or("one of them")?;
    let not_yet = Refused::NotAdded("light.lamp".to_owned());
    assert_eq!(first.report("on", Attributes::new()), Err(not_yet));
    // What its device calls it, and not what a person does.
    assert_eq!(first.name().as_deref(), Some("Lamp"));
    first.remove()?;
    assert_eq!(first.name(), None);
    assert_eq!(ids(&home.own_entities("mqtt")), ["2"]);
    assert_eq!(ids(&home.own_entities("hue")), ["1"]);
    assert!(home.own_entities("knx").is_empty());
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

/// A word that a device reports is a word. Whether it can be reached is what
/// its adapter says.
#[tokio::test]
async fn a_device_that_reports_the_word_unavailable_can_be_reached() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "1", "Lamp"), control)?;
    home.report(&lamp, "unavailable", Attributes::new())?;
    let ask = || {
        let data = json!({ "entity_id": lamp });
        let services = home.services();
        services.call("light", "turn_on", Some(data), None, false)
    };
    ask().await?;
    assert!(asked.try_recv().is_ok());
    // What is gone is gone, also when it is said twice.
    home.set_available(&lamp, false)?;
    home.set_available(&lamp, false)?;
    ask().await?;
    assert!(asked.try_recv().is_err());
    home.set_available(&lamp, true)?;
    assert!(home.states().is_state(&lamp, "unknown"));
    ask().await?;
    assert!(asked.try_recv().is_ok());
    home.stop().await?;
    Ok(())
}

/// A home that has taken two devices for one can tell them apart later. Both are
/// in the room where the one was.
#[test]
fn what_was_taken_for_one_device_becomes_two() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let identity = |id: &str| ("test".to_owned(), id.to_owned());
    let module = |ids: &[&str]| DeviceInfo {
        identifiers: ids.iter().map(|id| identity(id)).collect(),
        connections: vec![("mac".to_owned(), "00:00:5e:00:53:01".to_owned())],
        ..DeviceInfo::default()
    };
    let output = |id: &str, device: DeviceInfo| NewEntity {
        device: Some(device),
        ..entity("light", id, id)
    };
    home.add(output("a", module(&["a"])), None)?;
    home.add(output("b", module(&["b"])), None)?;
    let of = |id: &str| home.entities().get(id).and_then(|entry| entry.device_id);
    let one = of("light.a").ok_or("no device")?;
    assert_eq!(of("light.b").as_ref(), Some(&one));
    let hall = home.areas().create("Hall")?;
    home.devices().set_area(&one, Some(&hall.id))?;
    home.devices().rename(&one, Some("Module"))?;

    let both: BTreeSet<_> = ["a", "b", "c"].map(identity).into();
    // One that is alone there stays as it is.
    home.devices()
        .tell_apart(&BTreeSet::from([identity("b")]))?;
    assert_eq!(home.devices().list().len(), 1);
    assert!(home.devices().tell_apart(&both)?);
    assert!(!home.devices().tell_apart(&both)?);
    let alone = |id: &str| DeviceInfo {
        identifiers: vec![identity(id)],
        ..DeviceInfo::default()
    };
    home.add(output("a", alone("a")), None)?;
    home.add(output("b", alone("b")), None)?;
    assert_eq!(of("light.a"), Some(one));
    assert_ne!(of("light.a"), of("light.b"));
    let devices = home.devices().list();
    assert_eq!(devices.len(), 2);
    assert!(
        devices
            .iter()
            .all(|one| one.area_id.as_ref() == Some(&hall.id))
    );
    let names: BTreeSet<_> = devices
        .iter()
        .map(|one| one.name_by_user.as_deref())
        .collect();
    assert_eq!(names, BTreeSet::from([None, Some("Module")]));
    Ok(())
}

/// An adapter asks for the one device it means, and finds the one that the home
/// would take it for.
#[test]
fn a_device_is_found_by_what_it_is_known_by() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let name = |name: &str| ("test".to_owned(), name.to_owned());
    let address = |address: &str| ("mac".to_owned(), address.to_owned());
    let known = |identifiers: &[&str], connections: &[&str]| DeviceInfo {
        identifiers: identifiers.iter().map(|one| name(one)).collect(),
        connections: connections.iter().map(|one| address(one)).collect(),
        ..DeviceInfo::default()
    };
    let lamp = known(&["lamp", "old lamp"], &["00:00:5E:00:53:01"]);
    for (id, device) in [("1", lamp), ("2", known(&["plug"], &[]))] {
        let entity = NewEntity {
            device: Some(device),
            ..entity("light", id, id)
        };
        home.add_entity(entity, None)?;
    }
    let found = |device: &DeviceInfo| {
        let device = home.devices().find(device)?;
        let mut names = device.identifiers.into_iter().map(|(_, name)| name);
        names.next()
    };
    let is = |name: &str| Some(name.to_owned());
    assert_eq!(found(&known(&["old lamp"], &[])), is("lamp"));
    assert_eq!(found(&known(&["plug"], &[])), is("plug"));
    // In whichever way the address is written.
    for address in ["00:00:5e:00:53:01", "00-00-5E-00-53-01", "00005e005301"] {
        assert_eq!(found(&known(&["new"], &[address])), is("lamp"), "{address}");
    }
    // What it is called counts before its address, and the first name first.
    let both = known(&["new", "plug", "lamp"], &["00:00:5e:00:53:01"]);
    assert_eq!(found(&both), is("plug"));
    let nobody = known(&["new"], &["00:00:5e:00:53:02"]);
    assert_eq!(found(&nobody), None);
    assert_eq!(found(&DeviceInfo::default()), None);
    Ok(())
}

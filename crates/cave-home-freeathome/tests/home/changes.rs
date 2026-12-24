// SPDX-License-Identifier: Apache-2.0
//! Devices that come and go, get another name or another room, or do not
//! answer any more.

use crate::house::{BATH, HALL, KITCHEN, UUID, device, dimmer, serial, switch};
use crate::point::AccessPoint;
use crate::support::{Changes, House, TestResult, quick, within};
use cave_home_freeathome::{FreeAtHomeStatus, Pace};
use cave_home_hub::{Attributes, NewEntity};
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn a_new_device_appears() -> TestResult {
    let house = House::start().await?;
    let lamp = device(
        "Pantry",
        vec![dimmer("0012", "Pantry lamp", KITCHEN, "1", "100")],
    );
    house.point.changes(|house| {
        house["devices"][serial(40)] = lamp.clone();
        json!({ "devicesAdded": [serial(40)], "devices": { serial(40): lamp } })
    });
    house.until_state("light.pantry_lamp", "on").await?;
    assert_eq!(house.room("light.pantry_lamp"), "Kitchen");
    house
        .call("light.turn_off", "light.pantry_lamp", Value::Null)
        .await?;
    house.until_state("light.pantry_lamp", "off").await?;
    house.stop().await
}

/// The access point says that it is gone, so it is gone.
#[tokio::test]
async fn a_device_that_was_removed_is_gone() -> TestResult {
    let house = House::start().await?;
    house.point.changes(|house| {
        if let Some(devices) = house["devices"].as_object_mut() {
            devices.remove(&serial(1));
            devices.remove(&serial(15));
        }
        json!({ "devicesRemoved": [serial(1), serial(15)] })
    });
    let is_there = |id: &str| house.home.states().get(id).is_some();
    house
        .until("the weather station is gone", || {
            !is_there("sensor.terrace_wind_speed")
        })
        .await?;
    assert!(!is_there("light.kitchen_ceiling") && !is_there("binary_sensor.rain"));
    assert!(is_there("light.reading_lamp"));
    assert_eq!(house.home.entities().get("light.kitchen_ceiling"), None);
    house.stop().await
}

/// What is only not in the answer may come back, with the name a person has
/// given it. After a while it is gone.
#[tokio::test]
async fn a_device_that_is_missing_gets_some_time() -> TestResult {
    let pace = Pace {
        patience: Duration::from_millis(1500),
        ..quick()
    };
    let house = House::with(AccessPoint::start().await?, pace).await?;
    let id = "light.reading_lamp";
    house.home.entities().rename(id, Some("Grandma's lamp"))?;
    let lamp = std::cell::RefCell::new(Value::Null);
    house.point.changes(|house| {
        *lamp.borrow_mut() = house["devices"][serial(3)].take();
        json!({ "devices": { serial(4): {} } })
    });
    house.until_state(id, "unavailable").await?;
    house.point.changes(|house| {
        house["devices"][serial(3)] = lamp.borrow().clone();
        json!({ "devices": { serial(3): {} } })
    });
    house.until_state(id, "on").await?;
    assert_eq!(house.attribute(id, "friendly_name"), "Grandma's lamp");
    house.point.changes(|house| {
        house["devices"][serial(3)].take();
        json!({ "devices": { serial(4): {} } })
    });
    house
        .until("the lamp is gone", || {
            house.home.entities().get(id).is_none()
        })
        .await?;
    house.stop().await
}

/// An empty answer is no reason to forget a whole house.
#[tokio::test]
async fn an_access_point_that_knows_nothing_removes_nothing() -> TestResult {
    let house = House::start().await?;
    let known = house.home.entities().list().len();
    house.point.changes(|house| {
        house["devices"] = json!({});
        json!({ "devices": { serial(4): {} } })
    });
    house
        .until_state("light.kitchen_ceiling", "unavailable")
        .await?;
    // Also when all of the time has passed.
    tokio::time::sleep(3 * quick().patience).await;
    let looks = house.point.looks();
    house
        .point
        .send(&json!({ UUID: { "devices": { serial(4): {} } } }).to_string());
    house
        .until("somebody looks", || house.point.looks() > looks)
        .await?;
    tokio::time::sleep(quick().patience).await;
    assert_eq!(house.home.entities().list().len(), known);
    house.stop().await
}

/// The id stays, because automations go by it.
#[tokio::test]
async fn a_device_that_is_renamed_keeps_its_id() -> TestResult {
    let house = House::start().await?;
    let id = "switch.coffee_machine";
    house.point.changes(|house| {
        let unit = &mut house["devices"][serial(2)];
        unit["channels"]["ch0000"]["displayName"] = json!("Espresso");
        json!({ "devices": { serial(2): unit } })
    });
    house
        .until_has(id, "friendly_name", &json!("Espresso"))
        .await?;
    // The name of a person stays.
    house.home.entities().rename(id, Some("Mokka"))?;
    house.point.changes(|house| {
        let unit = &mut house["devices"][serial(2)];
        unit["channels"]["ch0000"]["displayName"] = json!("Kettle");
        unit["channels"]["ch0002"]["displayName"] = json!("Fountain");
        json!({ "devices": { serial(2): unit } })
    });
    house
        .until_has("switch.garden_pump", "friendly_name", &json!("Fountain"))
        .await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Mokka"));
    assert_eq!(house.state(id), "off");
    house.stop().await
}

#[tokio::test]
async fn a_device_goes_with_its_room() -> TestResult {
    let house = House::start().await?;
    // The whole device moves.
    house.point.changes(|house| {
        let lamp = &mut house["devices"][serial(1)];
        lamp["room"] = json!(HALL.1);
        lamp["channels"]["ch0000"]["room"] = json!(HALL.1);
        json!({ "devices": { serial(1): lamp } })
    });
    house
        .until("the lamp is in the hall", || {
            house.room("light.kitchen_ceiling") == "Hall (Ground floor)"
        })
        .await?;
    // One output of the unit in the cellar.
    house.point.changes(|house| {
        let unit = &mut house["devices"][serial(2)];
        unit["channels"]["ch0000"]["floor"] = json!(BATH.0);
        unit["channels"]["ch0000"]["room"] = json!(BATH.1);
        json!({ "devices": { serial(2): unit } })
    });
    house
        .until("the coffee machine is in the bath", || {
            house.room("switch.coffee_machine") == "Bath"
        })
        .await?;
    assert_eq!(house.room("switch.hall_light"), "Hall (Ground floor)");
    assert_eq!(house.room("switch.garden_pump"), "Garden");
    house.stop().await
}

/// Where a person has put it in the home, it stays, until it goes to another
/// room in the free@home app.
#[tokio::test]
async fn a_person_can_have_it_in_another_room() -> TestResult {
    let house = House::start().await?;
    let id = "switch.hall_light";
    let attic = house.home.areas().create("Attic")?;
    house.home.entities().set_area(id, Some(&attic.id))?;
    house.point.changes(|house| {
        let unit = &mut house["devices"][serial(2)];
        unit["channels"]["ch0001"]["displayName"] = json!("Hall lamp");
        json!({ "devices": { serial(2): unit } })
    });
    house
        .until_has(id, "friendly_name", &json!("Hall lamp"))
        .await?;
    assert_eq!(house.room(id), "Attic");
    // A lamp is where its device is, also when a person moves that.
    let lamp = "light.kitchen_ceiling";
    let device = house.home.entities().get(lamp);
    let device = device.and_then(|lamp| lamp.device_id).ok_or("no device")?;
    house.home.devices().set_area(&device, Some(&attic.id))?;
    assert_eq!(house.room(lamp), "Attic");
    let House {
        point,
        home,
        free_at_home,
        folder,
    } = house;
    free_at_home.stop().await;
    home.stop().await?;
    let house = House::again(point, folder, quick()).await?;
    house.until_state(id, "on").await?;
    assert_eq!(house.room(id), "Attic");
    house.stop().await
}

/// The access point says that two devices are gone, and later they are there
/// again. What a person had put somewhere else in the home is there, whatever
/// room the app has for it.
#[tokio::test]
async fn what_comes_back_is_where_a_person_has_put_it() -> TestResult {
    let house = House::start().await?;
    let attic = house.home.areas().create("Attic")?;
    // The one has a room of its own, and the other is where its device is.
    let (light, ceiling) = ("switch.hall_light", "light.kitchen_ceiling");
    house.home.entities().set_area(light, Some(&attic.id))?;
    let device = house.home.entities().get(ceiling);
    let device = device.and_then(|lamp| lamp.device_id).ok_or("no device")?;
    house.home.devices().set_area(&device, Some(&attic.id))?;
    let away = std::cell::RefCell::new([Value::Null, Value::Null]);
    house.point.changes(|house| {
        *away.borrow_mut() = [1, 2].map(|number| house["devices"][serial(number)].take());
        json!({ "devicesRemoved": [serial(1), serial(2)] })
    });
    house
        .until("both are gone", || {
            let known = house.home.entities();
            known.get(light).is_none() && known.get(ceiling).is_none()
        })
        .await?;
    house.point.changes(|house| {
        let [one, other] = away.take();
        house["devices"][serial(1)] = one;
        house["devices"][serial(2)] = other;
        json!({ "devicesAdded": [serial(1), serial(2)], "devices": { serial(1): {} } })
    });
    house.until_state(light, "on").await?;
    house
        .until("the other one is there", || {
            !["", "unavailable"].contains(&&*house.state(ceiling))
        })
        .await?;
    assert_eq!(house.room(light), "Attic");
    assert_eq!(house.room(ceiling), "Attic");
    // What nobody has moved is where the app has it.
    assert_eq!(house.room("switch.coffee_machine"), "Kitchen");
    house.stop().await
}

/// The unit in the cellar is where a person has put it, also when something new
/// is connected to it. What it switches goes its own way.
#[tokio::test]
async fn a_new_output_does_not_move_its_unit() -> TestResult {
    let house = House::start().await?;
    let attic = house.home.areas().create("Attic")?;
    let unit = house.home.entities().get("switch.hall_light");
    let unit = unit.and_then(|entity| entity.device_id).ok_or("no unit")?;
    house.home.devices().set_area(&unit, Some(&attic.id))?;
    let place = |channel: &str, (floor, room): (&str, &str)| {
        house.point.changes(|house| {
            let channel = &mut house["devices"][serial(2)]["channels"][channel];
            channel["floor"] = json!(floor);
            channel["room"] = json!(room);
            json!({ "devices": { serial(2): {} } })
        });
    };
    place("ch0003", KITCHEN);
    let id = "switch.unit_in_the_cellar";
    house.until_state(id, "off").await?;
    let room = || {
        house
            .home
            .devices()
            .get(&unit)
            .and_then(|unit| unit.area_id)
    };
    house
        .until("it has a room", || house.room(id) == "Kitchen")
        .await?;
    assert_eq!(room().as_ref(), Some(&attic.id));

    // The unit moves in the app, and a lamp that a person has put somewhere
    // else does not.
    let pump = "switch.garden_pump";
    house.home.entities().set_area(pump, Some(&attic.id))?;
    house.point.changes(|house| {
        house["devices"][serial(2)]["room"] = json!(HALL.1);
        json!({ "devices": { serial(2): {} } })
    });
    house
        .until("the unit is in the hall", || {
            room() != Some(attic.id.clone())
        })
        .await?;
    house.until_heard().await?;
    assert_eq!(house.room(pump), "Attic");
    assert_eq!(house.room("switch.hall_light"), "Hall (Ground floor)");
    assert_eq!(house.room("switch.coffee_machine"), "Kitchen");
    house.stop().await
}

#[tokio::test]
async fn a_room_with_another_name_stays_the_same_room() -> TestResult {
    let house = House::start().await?;
    let before = house.home.entities().area_of("light.kitchen_ceiling");
    let before = before.ok_or("no room")?;
    house.point.changes(|house| {
        house["floorplan"]["floors"]["01"]["rooms"]["01"]["name"] = json!("Galley");
        json!({ "devices": { serial(1): {} } })
    });
    house
        .until("the room has its name", || {
            house.room("light.kitchen_ceiling") == "Galley"
        })
        .await?;
    let after = house.home.entities().area_of("switch.coffee_machine");
    assert_eq!(after.map(|area| area.id), Some(before.id));
    // The hall upstairs is the only one now.
    house.point.changes(|house| {
        house["floorplan"]["floors"]["01"]["rooms"]["03"]["name"] = json!("Bath");
        json!({ "devices": { serial(1): {} } })
    });
    house
        .until("the hall has a shorter name", || {
            house.room("cover.roof_window") == "Hall"
        })
        .await?;
    assert_eq!(house.room("switch.hall_light"), "Bath (Ground floor)");
    assert_eq!(house.room("switch.bath_fan"), "Bath (Upstairs)");
    house.stop().await
}

/// The new name is that of a room a person has made: the things go there.
#[tokio::test]
async fn a_room_can_get_the_name_of_another_one() -> TestResult {
    let house = House::start().await?;
    let pantry = house.home.areas().create("Pantry")?;
    house.point.changes(|house| {
        house["floorplan"]["floors"]["01"]["rooms"]["01"]["name"] = json!("Pantry");
        json!({ "devices": { serial(1): {} } })
    });
    for id in ["light.kitchen_ceiling", "switch.coffee_machine"] {
        house
            .until("it is in the pantry", || {
                let area = house.home.entities().area_of(id);
                area.is_some_and(|area| area.id == pantry.id)
            })
            .await?;
    }
    house.stop().await
}

/// The installer has set the output up anew: commands go where it listens now.
#[tokio::test]
async fn commands_follow_a_device_that_was_set_up_anew() -> TestResult {
    let house = House::start().await?;
    house.point.changes(|house| {
        let channel = &mut house["devices"][serial(25)]["channels"]["ch0000"];
        let input = channel["inputs"]["idp0000"].take();
        channel["inputs"] = json!({ "idp0007": input });
        json!({ "devices": { serial(25): {} } })
    });
    house
        .until("somebody looks", || house.point.looks() == 2)
        .await?;
    house.until_heard().await?;
    // The answer may still be on its way.
    tokio::time::sleep(Duration::from_millis(300)).await;
    house
        .call("switch.turn_on", "switch.bath_fan", Value::Null)
        .await?;
    house.until_state("switch.bath_fan", "on").await?;
    house.stop().await
}

/// A device without power or with an empty battery.
#[tokio::test]
async fn a_device_that_does_not_answer_is_not_available() -> TestResult {
    let house = House::start().await?;
    let answers = |is_lost: bool| {
        house.point.changes(|house| {
            house["devices"][serial(8)]["unresponsive"] = json!(is_lost);
            json!({ "devices": { serial(8): { "unresponsive": is_lost } } })
        });
    };
    let id = "climate.living_room_heating";
    answers(true);
    house.until_state(id, "unavailable").await?;
    assert_eq!(house.state("climate.bedroom_heating"), "heat_cool");
    house.call("climate.turn_off", id, Value::Null).await?;
    assert_eq!(house.point.written(), []);
    answers(false);
    house.until_state(id, "heat_cool").await?;
    assert_eq!(house.attribute(id, "temperature"), json!(21.5));
    house.stop().await
}

/// Something that nobody has put into a room is not used, and is there as soon
/// as it has one.
#[tokio::test]
async fn a_thing_without_a_room_waits_for_one() -> TestResult {
    let house = House::start().await?;
    assert_eq!(house.state("switch.unit_in_the_cellar"), "");
    house.point.changes(|house| {
        let spare = &mut house["devices"][serial(2)]["channels"]["ch0003"];
        spare["floor"] = json!(BATH.0);
        json!({ "devices": { serial(2): {} } })
    });
    // It has no name of its own, and no room but a floor.
    house
        .until_state("switch.unit_in_the_cellar", "off")
        .await?;
    assert_eq!(house.room("switch.unit_in_the_cellar"), "Upstairs");
    house.stop().await
}

/// Somebody who changes many things in the app does not make the access point
/// say everything every time.
#[tokio::test]
async fn many_changes_are_looked_at_once() -> TestResult {
    let house = House::start().await?;
    let before = house.point.looks();
    let lamp = device("Lamp", vec![switch("0007", "Last lamp", KITCHEN, "1")]);
    for number in 100..200 {
        house.point.changes(|house| {
            house["devices"][serial(number)] = lamp.clone();
            json!({ "devicesAdded": [serial(number)] })
        });
    }
    house.until_state("switch.last_lamp_100", "on").await?;
    let looks = house.point.looks() - before;
    assert!(looks <= 5, "{looks}");
    house.stop().await
}

/// One change after the other: the access point is not asked for everything
/// each time.
#[tokio::test]
async fn there_is_a_pause_between_two_looks() -> TestResult {
    let pace = Pace {
        look_gap: Duration::from_secs(2),
        ..quick()
    };
    let house = House::with(AccessPoint::start().await?, pace).await?;
    for _ in 0..15 {
        house
            .point
            .changes(|house| json!({ "devices": house["devices"] }));
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    assert!(house.point.looks() <= 2, "{}", house.point.looks());
    house
        .until("somebody looks", || house.point.looks() == 2)
        .await?;
    house.stop().await
}

/// Somebody looks, and nothing is new: nobody is told anything.
#[tokio::test]
async fn what_is_as_before_is_not_said_again() -> TestResult {
    let house = House::start().await?;
    let changed = Changes::told_by(&house.home, "state_changed", "light.reading_lamp");
    let reported = Changes::told_by(&house.home, "state_reported", "light.reading_lamp");
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    house
        .until("somebody looks", || house.point.looks() == 2)
        .await?;
    house.point.says("Reading lamp", 256, "1")?;
    house.until_heard().await?;
    assert!(changed.so_far().is_empty() && reported.so_far().is_empty());
    house.stop().await
}

/// It is missing, and then the connection is lost for a long time: what is
/// missing afterwards gets all of its time again.
#[tokio::test]
async fn time_without_a_connection_does_not_count() -> TestResult {
    let pace = Pace {
        patience: Duration::from_millis(1500),
        ..quick()
    };
    let mut house = House::with(AccessPoint::start().await?, pace).await?;
    let id = "light.reading_lamp";
    house.point.changes(|house| {
        house["devices"][serial(3)].take();
        json!({ "devices": { serial(4): {} } })
    });
    house.until_state(id, "unavailable").await?;
    house.point.goes_away().await;
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    tokio::time::sleep(Duration::from_millis(1600)).await;
    house.point.comes_back().await?;
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house.until_heard().await?;
    assert_eq!(house.state(id), "unavailable");
    house
        .until("the lamp is gone", || {
            house.home.entities().get(id).is_none()
        })
        .await?;
    house.stop().await
}

/// It is removed while the answer that still has it is on its way.
#[tokio::test]
async fn a_removed_device_does_not_come_back() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow = Duration::from_millis(400));
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    house
        .until("somebody looks", || house.point.looks() == 2)
        .await?;
    let id = "light.reading_lamp";
    let changes = Changes::of(&house.home, id);
    house.point.changes(|house| {
        house["devices"][serial(3)].take();
        json!({ "devicesRemoved": [serial(3)] })
    });
    house
        .until("the lamp is gone", || {
            house.home.entities().get(id).is_none()
        })
        .await?;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(changes.so_far(), ["removed"]);
    house.stop().await
}

/// A person has removed a thing from the home that is still there in the app.
/// It stays away, and the others stay as they are.
#[tokio::test]
async fn a_thing_that_a_person_has_removed_leaves_the_others_alone() -> TestResult {
    let mut house = House::start().await?;
    let gone = [
        "light.kitchen_ceiling",
        "button.stairs_light",
        "lock.front_door",
    ];
    for id in gone {
        house.home.remove_entity(id)?;
    }
    house.point.says("Kitchen ceiling", 256, "0")?;
    house.point.says("Bedroom ceiling", 256, "1")?;
    house.until_state("light.bedroom_ceiling", "on").await?;
    // Also when somebody looks at everything.
    house.point.changes(|house| {
        // One of them has another name in the app now.
        let text = house["devices"].to_string();
        let text = text.replace("Kitchen ceiling", "Kitchen lamp");
        house["devices"] = text.parse().unwrap_or_default();
        json!({ "devices": house["devices"] })
    });
    let looks = house.point.looks();
    house
        .until("somebody has looked", || house.point.looks() > looks)
        .await?;
    house.until_heard().await?;
    house.point.says("Bedroom ceiling", 256, "0")?;
    house.until_state("light.bedroom_ceiling", "off").await?;
    // And when the connection is lost and comes back.
    house.point.goes_away().await;
    house
        .until_state("light.bedroom_ceiling", "unavailable")
        .await?;
    house.point.comes_back().await?;
    house.until_state("light.bedroom_ceiling", "off").await?;
    assert!(house.home.entities().get("light.kitchen_lamp").is_none());
    for id in gone {
        assert!(house.home.entities().get(id).is_none(), "{id}");
    }
    let shared = house.home.clone();
    within(house.free_at_home.stop()).await?;
    assert!(
        shared
            .states()
            .is_state("light.bedroom_ceiling", "unavailable")
    );
    within(shared.stop()).await??;
    Ok(())
}

/// Its name can belong to something else then, which nobody speaks for.
#[tokio::test]
async fn the_name_of_a_removed_thing_can_be_given_away() -> TestResult {
    let house = House::start().await?;
    let id = "light.kitchen_ceiling";
    house.home.remove_entity(id)?;
    let other = house.home.add(
        NewEntity {
            platform: "test".to_owned(),
            unique_id: "other".to_owned(),
            domain: "light".to_owned(),
            name: "Kitchen ceiling".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some(id));
    other.report("on", Attributes::new())?;
    house.point.says("Kitchen ceiling", 256, "0")?;
    house.point.says("Bedroom ceiling", 256, "1")?;
    house.until_state("light.bedroom_ceiling", "on").await?;
    assert_eq!(house.state(id), "on");
    house.stop().await
}

/// Something is missing for a long time. The home goes on looking.
#[tokio::test]
async fn a_long_patience_does_not_keep_anybody_from_looking() -> TestResult {
    let pace = Pace {
        patience: Duration::from_secs(3600),
        look_again: Duration::from_millis(100),
        ..quick()
    };
    let mut house = House::start().await?;
    house.free_at_home.stop().await;
    let config = crate::support::config(&house.point, house.folder.path(), pace);
    house.point.changes(|house| {
        if let Some(devices) = house["devices"].as_object_mut() {
            devices.remove(&serial(3));
        }
        Value::Null
    });
    house.free_at_home = cave_home_freeathome::FreeAtHome::start(&config, &house.home)?;
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    assert_eq!(house.state("light.reading_lamp"), "unavailable");
    let looks = house.point.looks();
    house
        .until("somebody looks again", || house.point.looks() > looks + 2)
        .await?;
    house.stop().await
}

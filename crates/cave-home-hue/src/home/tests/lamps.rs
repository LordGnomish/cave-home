// SPDX-License-Identifier: Apache-2.0
//! The lamps and rooms of a bridge in the home, and what happens to them in
//! the Hue app.

use super::house::{House, ROOMS, connect, group, house, lamp, quick, until};
use super::support::{TestResult, within};
use cave_home_hub::{Home, HomeConfig};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[tokio::test]
async fn fifty_lamps_are_in_their_eight_rooms() -> TestResult {
    let house = House::start(house(50, &ROOMS)).await?;
    let rooms: Vec<String> = house
        .home
        .areas()
        .list()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(rooms.len(), ROOMS.len(), "{rooms:?}");
    for number in 1..=50 {
        let id = format!("light.lamp_{number}");
        let state = house.state(&id)?;
        assert_eq!(state.state, "off");
        assert_eq!(state.name(), format!("Lamp {number}"));
        assert_eq!(house.room(&id).as_deref(), Some(ROOMS[(number - 1) % 8]));
    }
    // And the lamps of each room together.
    for (name, id) in [
        ("Kitchen", "light.kitchen"),
        ("Çocuk odası", "light.cocuk_odasi"),
        ("Büro", "light.buro"),
    ] {
        assert_eq!(house.state(id)?.name(), name);
        assert_eq!(house.room(id).as_deref(), Some(name));
        assert_eq!(house.attribute(id, "is_hue_group")?, json!(true));
    }
    assert_eq!(house.home.states().all(Some("light")).len(), 58);
    assert_eq!(
        house.attribute("light.buro", "entity_id")?,
        json!([
            "light.lamp_14",
            "light.lamp_22",
            "light.lamp_30",
            "light.lamp_38",
            "light.lamp_46",
            "light.lamp_6"
        ])
    );
    house.stop().await
}

#[tokio::test]
async fn a_change_from_outside_is_there_within_a_second() -> TestResult {
    let house = House::start(house(8, &ROOMS)).await?;
    let pressed = Instant::now();
    house.bridge.happens(
        "update",
        &json!([
            {"id": "l1", "type": "light", "on": {"on": true}, "dimming": {"brightness": 40.0}},
            {"id": "r1-lamps", "type": "grouped_light", "on": {"on": true}},
        ]),
    )?;
    house.is("light.kitchen", "on").await?;
    assert!(
        pressed.elapsed() < Duration::from_secs(1),
        "{:?}",
        pressed.elapsed()
    );
    assert!(house.home.states().is_state("light.lamp_1", "on"));
    assert_eq!(house.attribute("light.lamp_1", "brightness")?, json!(102));
    assert_eq!(house.attribute("light.kitchen", "brightness")?, json!(102));
    assert!(house.home.states().is_state("light.lamp_2", "off"));
    house.stop().await
}

#[tokio::test]
async fn a_lamp_without_power_is_not_available() -> TestResult {
    let house = House::start(house(1, &["Kitchen"])).await?;
    let radio =
        |status| json!([{"id": "d1-radio", "type": "zigbee_connectivity", "status": status}]);
    house
        .bridge
        .happens("update", &radio("connectivity_issue"))?;
    house.is("light.lamp_1", "unavailable").await?;
    // Nobody asks it for anything.
    house
        .light("turn_on", json!({"entity_id": "light.lamp_1"}))
        .await?;
    assert!(house.bridge.commands().is_empty());
    house.bridge.happens("update", &radio("connected"))?;
    house.is("light.lamp_1", "off").await?;
    house.stop().await
}

#[tokio::test]
async fn a_new_name_a_new_room_and_no_lamp_any_more() -> TestResult {
    let house = House::start(house(3, &["Kitchen", "Hall"])).await?;
    house.bridge.happens(
        "update",
        &json!([{"id": "d1", "type": "device", "metadata": {"name": "Über dem Tisch"}}]),
    )?;
    until("the new name is there", || {
        house
            .state("light.lamp_1")
            .is_ok_and(|state| state.name() == "Über dem Tisch")
    })
    .await?;

    // Lamp 1 goes from the kitchen to a room that is new.
    let lamp_1 = json!({"rid": "d1", "rtype": "device"});
    house.bridge.happens(
        "update",
        &json!([{"id": "r1", "type": "room", "children": [{"rid": "d3", "rtype": "device"}]}]),
    )?;
    house
        .bridge
        .happens("add", &json!(group("room", "r9", "Pantry", &[])))?;
    house.bridge.happens(
        "update",
        &json!([{"id": "r9", "type": "room", "children": [lamp_1]}]),
    )?;
    until("the lamp is in the pantry", || {
        house.room("light.lamp_1").as_deref() == Some("Pantry")
    })
    .await?;
    assert_eq!(house.room("light.lamp_3").as_deref(), Some("Kitchen"));

    // The kitchen gets another name, and everything in it stays there.
    house.bridge.happens(
        "update",
        &json!([{"id": "r1", "type": "room", "metadata": {"name": "Cooking"}}]),
    )?;
    until("the room has its new name", || {
        house.room("light.lamp_3").as_deref() == Some("Cooking")
    })
    .await?;
    assert_eq!(house.state("light.kitchen")?.name(), "Cooking");
    let rooms: Vec<String> = house
        .home
        .areas()
        .list()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(rooms, ["Hall", "Cooking", "Pantry"]);

    house.bridge.happens(
        "delete",
        &json!([{"id": "l2", "type": "light"}, {"id": "d2", "type": "device"}]),
    )?;
    until("the lamp is gone", || {
        house.home.states().get("light.lamp_2").is_none()
    })
    .await?;
    assert!(house.home.entities().get("light.lamp_2").is_none());
    house.stop().await
}

#[tokio::test]
async fn a_lamp_and_a_zone_that_are_added_appear() -> TestResult {
    let house = House::start(house(2, &["Kitchen"])).await?;
    house
        .bridge
        .happens("add", &json!(lamp(3, "Reading lamp")))?;
    house
        .bridge
        .happens("add", &json!(group("zone", "z1", "Evening", &["l1", "l3"])))?;
    house.is("light.evening", "off").await?;
    house.is("light.reading_lamp", "off").await?;
    assert_eq!(house.room("light.reading_lamp"), None);
    assert_eq!(house.attribute("light.evening", "hue_type")?, json!("zone"));
    assert_eq!(
        house.attribute("light.evening", "lights")?,
        json!(["Lamp 1", "Reading lamp"])
    );
    // A zone is no room.
    assert_eq!(house.home.areas().list().len(), 1);
    house.stop().await
}

#[tokio::test]
async fn what_a_person_has_decided_in_the_home_survives_a_restart() -> TestResult {
    let mut house = House::start(house(2, &["Kitchen"])).await?;
    let home = &house.home;
    home.entities().rename("light.lamp_1", Some("Stove"))?;
    let cellar = home.areas().create("Cellar")?;
    home.entities().set_area("light.lamp_1", Some(&cellar.id))?;
    let lamp_2 = home
        .entities()
        .get("light.lamp_2")
        .and_then(|entity| entity.device_id);
    let lamp_2 = lamp_2.ok_or("the lamp has no device")?;
    home.devices().set_area(&lamp_2, Some(&cellar.id))?;
    within(house.devices.stop()).await?;
    within(house.home.stop()).await??;

    let data_dir = house.folder.path().to_owned();
    house.home = Home::start(HomeConfig { data_dir })?;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house.is("light.lamp_1", "off").await?;
    house.is("light.lamp_2", "off").await?;
    assert_eq!(house.state("light.lamp_1")?.name(), "Stove");
    assert_eq!(house.room("light.lamp_1").as_deref(), Some("Cellar"));
    assert_eq!(house.room("light.lamp_2").as_deref(), Some("Cellar"));
    assert_eq!(house.home.states().all(Some("light")).len(), 3);
    house.stop().await
}

#[tokio::test]
async fn a_lamp_of_a_kind_nobody_knows_does_not_hide_the_others() -> TestResult {
    let mut known = house(1, &["Kitchen"]);
    known.push(json!({"id": "l7", "type": "light"}));
    known.push(json!({"id": "g7", "type": "grouped_light", "owner": 7}));
    known.push(json!({"id": "x", "type": "something_new", "value": [1, 2]}));
    known.push(Value::Null);
    let house = House::start(known).await?;
    house.is("light.lamp_1", "off").await?;
    house.stop().await
}

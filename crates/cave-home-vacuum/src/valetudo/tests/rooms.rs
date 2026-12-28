// SPDX-License-Identifier: Apache-2.0
//! Each room that a robot knows is something to press: "Clean Kitchen".

use super::flat::{Answers, capability, map, map_of, robbie, room, someone};
use super::robot::TestRobot;
use super::support::{House, TestError, TestResult, with_robot};
use crate::label::Lang;
use serde_json::{Value, json};

const PLACE: [u32; 4] = [100, 100, 50, 50];

/// The buttons for the rooms of Robbie, each with what it is called.
fn rooms(house: &House) -> Vec<(String, String)> {
    let states = house.home.states().all(None);
    let rooms = states.iter().filter(|state| {
        let id = &state.entity_id;
        id.starts_with("button.robbie_clean_") && state.state != "unavailable"
    });
    let rooms = rooms.map(|state| (state.entity_id.clone(), state.name()));
    let mut rooms: Vec<_> = rooms.collect();
    rooms.sort();
    rooms
}

fn expected(rooms: &[(&str, &str)]) -> Vec<(String, String)> {
    let rooms = rooms.iter();
    let rooms = rooms.map(|(id, name)| (format!("button.robbie_{id}"), format!("Robbie {name}")));
    rooms.collect()
}

/// Press the button `id`, and see to which room the robot is sent.
async fn press(house: &House, robot: &mut TestRobot, id: &str) -> Result<Value, TestError> {
    house.call("button.press", id, json!({})).await?;
    let (path, body) = robot.order().await?;
    assert_eq!(path, capability("MapSegmentationCapability"));
    assert_eq!(body["iterations"], 1);
    Ok(body["segment_ids"].clone())
}

#[tokio::test]
async fn a_room_is_cleaned_with_one_press() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let all = [
        ("clean_bath", "Clean Bath"),
        ("clean_cocuk_odasi", "Clean Çocuk odası"),
        ("clean_hall", "Clean Hall"),
        ("clean_kitchen", "Clean Kitchen"),
    ];
    assert_eq!(rooms(&house), expected(&all));
    let kitchen = press(&house, &mut robot, "button.robbie_clean_kitchen").await?;
    assert_eq!(kitchen, json!(["16"]));
    let children = press(&house, &mut robot, "button.robbie_clean_cocuk_odasi").await?;
    assert_eq!(children, json!(["17"]));
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

/// The robot has made its map anew: the kitchen has another number, and its old
/// one is that of the bath. Whoever presses "Clean Kitchen" means the kitchen,
/// and what a person has called it stays.
#[tokio::test]
async fn a_room_is_the_one_with_its_name() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let kitchen = "button.robbie_clean_kitchen";
    house.home.entities().rename(kitchen, Some("Crumbs"))?;
    robot
        .has_map(&map_of(&[
            room("16", "Bath", PLACE),
            room("3", "Kitchen", PLACE),
        ]))
        .await?;
    house
        .until("there are two rooms", |house| rooms(house).len() == 2)
        .await?;
    assert_eq!(press(&house, &mut robot, kitchen).await?, json!(["3"]));
    let bath = "button.robbie_clean_bath";
    assert_eq!(press(&house, &mut robot, bath).await?, json!(["16"]));
    let state = house.home.states().get(kitchen).ok_or("no kitchen")?;
    assert_eq!(state.name(), "Crumbs");
    // For a room that is gone the robot goes nowhere.
    let hall = "button.robbie_clean_hall";
    house.call("button.press", hall, json!({})).await?;
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

/// Nobody has named them, or two have the same name: then the number says which
/// one it is.
#[tokio::test]
async fn rooms_that_a_name_does_not_tell_apart_have_their_number() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    robot
        .has_map(&map_of(&[
            room("1", "Bath", PLACE),
            room("2", "bath", PLACE),
            room("3", "3", PLACE),
            room("4", "***", PLACE),
            // A room can be called by the number of another one.
            room("5", "3", PLACE),
        ]))
        .await?;
    let all = [
        ("clean_3", "Clean 3"),
        ("clean_4", "Clean *** (4)"),
        ("clean_bath_1", "Clean Bath (1)"),
        ("clean_bath_2", "Clean bath (2)"),
        ("clean_room_3", "Clean room 3"),
    ];
    let all = expected(&all);
    house
        .until("each room has its button", |house| rooms(house) == all)
        .await?;
    for (id, number) in [
        ("clean_3", "5"),
        ("clean_4", "4"),
        ("clean_bath_1", "1"),
        ("clean_bath_2", "2"),
        ("clean_room_3", "3"),
    ] {
        let sent = press(&house, &mut robot, &format!("button.robbie_{id}")).await?;
        assert_eq!(sent, json!([number]), "{id}");
    }
    house.stop().await
}

/// There were two kitchens, and now their numbers are those of two baths. The
/// button for a kitchen, whatever a person calls it, does not clean a bath.
#[tokio::test]
async fn a_number_that_another_room_gets_is_another_button() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let two = |name| map_of(&[room("1", name, PLACE), room("2", name, PLACE)]);
    robot.has_map(&two("Kitchen")).await?;
    let kitchen = "button.robbie_clean_kitchen_1";
    house.until_it_is(kitchen, "unknown").await?;
    house.home.entities().rename(kitchen, Some("Crumbs"))?;
    robot.has_map(&two("Bath")).await?;
    let bath = "button.robbie_clean_bath_1";
    house.until_it_is(bath, "unknown").await?;
    assert_eq!(rooms(&house).len(), 2);
    house.call("button.press", kitchen, json!({})).await?;
    assert_eq!(robot.orders_so_far(), []);
    assert_eq!(press(&house, &mut robot, bath).await?, json!(["1"]));
    // It is the same one again, with what a person has called it.
    robot.has_map(&two("Kitchen")).await?;
    house.until_it_is(kitchen, "unknown").await?;
    let state = house.home.states().get(kitchen).ok_or("no kitchen")?;
    assert_eq!(state.name(), "Crumbs");
    assert_eq!(press(&house, &mut robot, kitchen).await?, json!(["1"]));
    house.stop().await
}

/// A robot that has lost its map for a while has not lost its rooms for good.
/// Its buttons are not available meanwhile, and are the same ones afterwards.
#[tokio::test]
async fn a_robot_without_a_map_keeps_its_rooms() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let kitchen = "button.robbie_clean_kitchen";
    robot.has_map(&map_of(&[])).await?;
    house.until_it_is(kitchen, "unavailable").await?;
    assert_eq!(rooms(&house), []);
    assert!(house.home.entities().get(kitchen).is_some());
    house.call("button.press", kitchen, json!({})).await?;
    assert_eq!(robot.orders_so_far(), []);
    robot.has_map(&map()).await?;
    house
        .until("the rooms are back", |house| rooms(house).len() == 4)
        .await?;
    assert_eq!(press(&house, &mut robot, kitchen).await?, json!(["16"]));
    house.stop().await
}

#[tokio::test]
async fn one_that_cannot_be_sent_to_a_room_has_no_button_for_it() -> TestResult {
    let answers: Answers = someone("PlainBlueFox", "X9");
    let robot = TestRobot::start(answers).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    let shown = house.shown();
    let buttons = shown.iter().filter(|(id, _)| id.starts_with("button."));
    assert_eq!(buttons.count(), 0, "{shown:?}");
    house.stop().await
}

#[tokio::test]
async fn a_room_is_called_in_the_language_of_the_home() -> TestResult {
    for (lang, id, called) in [
        (
            Lang::De,
            "button.robbie_hall_reinigen",
            "Robbie Hall reinigen",
        ),
        (
            Lang::Tr,
            "button.robbie_temizle_hall",
            "Robbie Temizle: Hall",
        ),
    ] {
        let robot = TestRobot::start(robbie()).await?;
        let mut config = with_robot(&robot)?;
        config.language = lang;
        let house = House::start(config)?;
        house.until_it_is("vacuum.robbie", "docked").await?;
        let state = house.home.states().get(id).ok_or(id)?;
        assert_eq!(state.name(), called);
        house.stop().await?;
    }
    Ok(())
}

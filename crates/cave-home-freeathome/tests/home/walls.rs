// SPDX-License-Identifier: Apache-2.0
//! Wall switches and the door bell: events, each of them once.

use crate::house::{UUID, serial};
use crate::point::{AccessPoint, Line};
use crate::support::{Changes, House, TestResult, quick};
use cave_home_freeathome::FreeAtHomeStatus;
use serde_json::{Value, json};

#[tokio::test]
async fn every_press_is_an_event() -> TestResult {
    let house = House::start().await?;
    for (id, name, class, presses) in [
        (
            "event.sink_left_wall_switch",
            "Sink left",
            "button",
            vec![(1, "1", "on"), (1, "1", "on"), (1, "0", "off")],
        ),
        (
            "event.sink_right_wall_switch",
            "Sink right",
            "button",
            vec![
                (1, "1", "on"),
                (16, "9", "longpress_up"),
                (16, "8", "longpress_up_release"),
                (16, "1", "longpress_down"),
                (16, "0", "longpress_down_release"),
            ],
        ),
        (
            "event.bed_wall_switch",
            "Bed",
            "button",
            vec![
                (32, "0", "move_up"),
                (32, "1", "move_down"),
                (33, "0", "step_up"),
                (33, "1", "step_down"),
            ],
        ),
        (
            "event.cellar_stairs_wall_switch",
            "Cellar stairs",
            "button",
            vec![(2, "1", "on"), (2, "0", "off")],
        ),
        (
            "event.door_bell",
            "Door bell",
            "doorbell",
            vec![(2, "1", "ring")],
        ),
    ] {
        assert_eq!(house.attribute(id, "device_class"), json!(class));
        assert_eq!(house.attribute(id, "event_type"), Value::Null);
        // The first press of a switch that was pressed before says what the
        // access point may only repeat.
        house.point.says(name, presses[0].0, "?")?;
        for (pairing, value, event) in presses {
            let before = house.state(id);
            house.point.says(name, pairing, "?")?;
            house.point.says(name, pairing, value)?;
            house
                .until("the press is there", || house.state(id) != before)
                .await?;
            assert_eq!(house.attribute(id, "event_type"), json!(event), "{id}");
            let types = house.attribute(id, "event_types");
            let types = types.as_array().cloned().unwrap_or_default();
            assert!(types.contains(&json!(event)), "{id}: {types:?}");
        }
    }
    house.stop().await
}

/// Several presses in one millisecond are several all the same: each one is
/// later than the one before.
#[tokio::test]
async fn every_press_has_a_time_of_its_own() -> TestResult {
    let house = House::start().await?;
    let id = "event.sink_left_wall_switch";
    let changes = Changes::of(&house.home, id);
    for number in 0..40 {
        let value = if number % 2 == 0 { "1" } else { "0" };
        house.point.says("Sink left", 1, value)?;
    }
    house.until_heard().await?;
    let presses = changes.so_far();
    assert_eq!(presses.len(), 40);
    assert!(presses.is_sorted_by(|one, next| one < next), "{presses:?}");
    house.stop().await
}

/// A bell that stops ringing does not ring.
#[tokio::test]
async fn the_end_of_the_ringing_is_no_ringing() -> TestResult {
    let house = House::start().await?;
    let changes = Changes::of(&house.home, "event.door_bell");
    house.point.says("Door bell", 2, "1")?;
    house.point.says("Door bell", 2, "0")?;
    house.until_heard().await?;
    assert_eq!(changes.so_far().len(), 1);
    house.stop().await
}

/// What is written to a wall switch is not said by it.
#[tokio::test]
async fn only_the_switch_itself_is_pressed() -> TestResult {
    let house = House::start().await?;
    let address = format!("{}/ch0000/idp0000", serial(21));
    let written = json!({ UUID: { "datapoints": { address: "1" } } });
    house.point.send(&written.to_string());
    house.until_heard().await?;
    assert_eq!(house.state("event.cellar_stairs_wall_switch"), "unknown");
    house.stop().await
}

/// After a start the access point says once more how everything is. Nobody has
/// pressed anything.
#[tokio::test]
async fn what_is_only_repeated_is_no_press() -> TestResult {
    let point = AccessPoint::start().await?;
    point.behave(|manners| manners.line = Line::Repeats);
    let mut house = House::with(point, quick()).await?;
    house.until_heard().await?;
    let id = "event.landing_switch_wall_switch";
    assert_eq!(house.state(id), "unknown");

    // It said `1` before, and somebody presses it once more.
    house.point.says("Landing switch", 1, "1")?;
    house
        .until("the press is there", || house.state(id) != "unknown")
        .await?;
    let pressed = house.state(id);
    // An automation would take anything else for a press.
    let changes = Changes::of(&house.home, id);

    // The access point starts again, and the switch was not touched.
    house.point.goes_away().await;
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    house.point.behave(|manners| manners.line = Line::Usual);
    house.point.comes_back().await?;
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house.until_state("light.kitchen_ceiling", "on").await?;
    // It takes its time to say so.
    house.point.repeats();
    house.until_heard().await?;
    assert_eq!(house.state(id), pressed);
    assert_eq!(house.attribute(id, "event_type"), json!("on"));
    assert_eq!(changes.so_far(), Vec::<String>::new());
    assert_eq!(house.state("event.bed_wall_switch"), "unknown");

    // It was pressed while the connection was lost, or a moment later: that
    // is new.
    house.point.says("Landing switch", 1, "0")?;
    house.until_has(id, "event_type", &json!("off")).await?;
    house.stop().await
}

/// Somebody rings while the home still asks how everything is.
#[tokio::test]
async fn a_ring_while_the_home_starts_is_heard() -> TestResult {
    let point = AccessPoint::start().await?;
    point.behave(|manners| manners.slow = std::time::Duration::from_millis(400));
    let folder = crate::support::Scratch::new()?;
    let data_dir = folder.path().to_owned();
    let home = cave_home_hub::Home::start(cave_home_hub::HomeConfig { data_dir })?;
    let config = crate::support::config(&point, folder.path(), quick());
    let free_at_home = cave_home_freeathome::FreeAtHome::start(&config, &home)?;
    let house = House {
        point,
        home,
        free_at_home,
        folder,
    };
    house
        .until("somebody asks", || house.point.looks() == 1)
        .await?;
    // What it only says once more is no ring.
    house.point.repeats();
    house.point.says("Door bell", 2, "1")?;
    house.point.says("Door bell", 2, "0")?;
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house
        .until_has("event.door_bell", "event_type", &json!("ring"))
        .await?;
    house.until_heard().await?;
    assert_eq!(house.state("event.sink_left_wall_switch"), "unknown");
    assert_eq!(house.state("event.bed_wall_switch"), "unknown");
    house.stop().await
}

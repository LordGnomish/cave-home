// SPDX-License-Identifier: Apache-2.0
//! Movement, windows, the weather, smoke, and the door.

use crate::support::{House, TestResult, config, quick};
use cave_home_freeathome::{FreeAtHome, FreeAtHomeConfig};
use cave_home_hub::{Home, HomeConfig};
use serde_json::{Value, json};

#[tokio::test]
async fn sensors_have_the_classes_and_units_of_home_assistant() -> TestResult {
    let house = House::start().await?;
    for (id, class, unit) in [
        ("sensor.hall_sensor_brightness", "illuminance", "lx"),
        ("sensor.sun_brightness", "illuminance", "lx"),
        ("sensor.outside_temperature", "temperature", "°C"),
        ("sensor.terrace_wind_speed", "wind_speed", "m/s"),
        ("sensor.terrace_wind_force", "wind_speed", "Beaufort"),
    ] {
        let names = ["device_class", "unit_of_measurement", "state_class"];
        assert_eq!(
            house.attributes(id, &names),
            json!({
                "device_class": class, "unit_of_measurement": unit, "state_class": "measurement",
            }),
            "{id}"
        );
    }
    for (id, class) in [
        ("binary_sensor.hall_sensor_motion", "motion"),
        ("binary_sensor.kitchen_window", "window"),
        ("binary_sensor.rain", "moisture"),
        ("binary_sensor.outside_frost", "cold"),
        ("binary_sensor.sun_bright_light", "light"),
        ("binary_sensor.terrace_strong_wind", "moving"),
        ("binary_sensor.landing_smoke_detector", "smoke"),
        ("binary_sensor.boiler_carbon_monoxide", "carbon_monoxide"),
        ("sensor.bath_window_window_position", "enum"),
    ] {
        assert_eq!(house.attribute(id, "device_class"), json!(class), "{id}");
        // Rain has the class of a leak and is none.
        let danger = (class == "moisture").then_some(false);
        assert_eq!(house.attribute(id, "danger"), json!(danger), "{id}");
    }
    house.stop().await
}

#[tokio::test]
async fn sensors_say_what_they_notice() -> TestResult {
    let house = House::start().await?;
    for (name, pairing, value, id, state) in [
        (
            "Hall sensor",
            6,
            "1",
            "binary_sensor.hall_sensor_motion",
            "on",
        ),
        (
            "Hall sensor",
            6,
            "0",
            "binary_sensor.hall_sensor_motion",
            "off",
        ),
        (
            "Hall sensor",
            1027,
            "7.25",
            "sensor.hall_sensor_brightness",
            "7.25",
        ),
        (
            "Kitchen window",
            53,
            "1",
            "binary_sensor.kitchen_window",
            "on",
        ),
        (
            "Bath window",
            41,
            "100",
            "sensor.bath_window_window_position",
            "open",
        ),
        (
            "Bath window",
            41,
            "0",
            "sensor.bath_window_window_position",
            "closed",
        ),
        (
            "Bath window",
            41,
            "5",
            "sensor.bath_window_window_position",
            "unknown",
        ),
    ] {
        house.point.says(name, pairing, value)?;
        house.until_state(id, state).await?;
    }
    house.stop().await
}

#[tokio::test]
async fn the_weather_and_the_detectors_say_what_they_notice() -> TestResult {
    let house = House::start().await?;
    for (name, pairing, value, id, state) in [
        ("Rain", 39, "1", "binary_sensor.rain", "on"),
        (
            "Outside",
            1024,
            "-12.5",
            "sensor.outside_temperature",
            "-12.5",
        ),
        (
            "Outside",
            1024,
            "NaN",
            "sensor.outside_temperature",
            "unknown",
        ),
        ("Outside", 38, "1", "binary_sensor.outside_frost", "on"),
        (
            "Terrace",
            1028,
            "14.75",
            "sensor.terrace_wind_speed",
            "14.75",
        ),
        ("Terrace", 1025, "7", "sensor.terrace_wind_force", "7"),
        (
            "Terrace",
            37,
            "1",
            "binary_sensor.terrace_strong_wind",
            "on",
        ),
        (
            "Landing smoke detector",
            707,
            "1",
            "binary_sensor.landing_smoke_detector",
            "on",
        ),
        (
            "Boiler",
            708,
            "1",
            "binary_sensor.boiler_carbon_monoxide",
            "on",
        ),
    ] {
        house.point.says(name, pairing, value)?;
        house.until_state(id, state).await?;
    }
    house.stop().await
}

/// Nobody has tried a door opener that somebody has, so it comes when somebody asks
/// for it. One from before stays until somebody says no, because rules go by it. The
/// rest of the house is there.
#[tokio::test]
async fn a_door_opener_is_there_when_somebody_asks_for_it() -> TestResult {
    let id = "lock.front_door";
    let mut house = House::start().await?;
    assert_eq!(house.state(id), "locked");
    for (locks, is_there) in [(None, true), (Some(false), false), (None, false)] {
        let House {
            point,
            home,
            free_at_home,
            folder,
        } = house;
        free_at_home.stop().await;
        home.stop().await?;
        let home = Home::start(HomeConfig {
            data_dir: folder.path().to_owned(),
        })?;
        let settings = FreeAtHomeConfig {
            locks,
            ..config(&point, folder.path(), quick())
        };
        let free_at_home = FreeAtHome::start(&settings, &home)?;
        house = House {
            point,
            home,
            free_at_home,
            folder,
        };
        house.until_state("light.kitchen_ceiling", "on").await?;
        if is_there {
            house.until_state(id, "locked").await?;
            continue;
        }
        // It is not there any more, and nobody opens it.
        house
            .until("the door has gone", || house.state(id).is_empty())
            .await?;
        house.call("lock.unlock", id, Value::Null).await?;
        assert_eq!(house.point.commands("Front door"), []);
    }
    house.stop().await
}

#[tokio::test]
async fn the_door_opens_and_closes_by_itself() -> TestResult {
    let house = House::start().await?;
    let id = "lock.front_door";
    house.call("lock.unlock", id, Value::Null).await?;
    house.until_state(id, "unlocked").await?;
    // The opener lets go after a few seconds.
    house.point.says("Front door", 256, "0")?;
    house.until_state(id, "locked").await?;
    house.call("lock.lock", id, Value::Null).await?;
    let written = house.point.commands("Front door");
    assert_eq!(written, [(2, "1".to_owned()), (2, "0".to_owned())]);
    house.stop().await
}

/// A trigger has no state but when it was pressed, and that only if the access
/// point has taken it.
#[tokio::test]
async fn a_trigger_is_a_button() -> TestResult {
    let house = House::start().await?;
    let id = "button.stairs_light";
    house
        .point
        .behave(|manners| manners.obeys = crate::point::Obeys::Not);
    house.refused("button.press", id, Value::Null).await?;
    assert_eq!(house.state(id), "unknown");
    house
        .point
        .behave(|manners| manners.obeys = crate::point::Obeys::Aloud);
    house.call("button.press", id, Value::Null).await?;
    house
        .until("the press is shown", || house.state(id) != "unknown")
        .await?;
    let first = house.state(id);
    assert!(first.ends_with("+00:00") && first.len() == 29, "{first}");
    // Whatever else happens in the house, it stays as it was.
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    let looks = house.point.looks();
    house
        .until("somebody has looked", || house.point.looks() > looks)
        .await?;
    house.until_heard().await?;
    assert_eq!(house.state(id), first);
    assert_eq!(house.point.commands("Stairs light").len(), 2);
    house.stop().await
}

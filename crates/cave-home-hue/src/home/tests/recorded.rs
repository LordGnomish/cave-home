// SPDX-License-Identifier: Apache-2.0
//! What a real bridge has said (`tests/recordings`), and what Home Assistant
//! 2026.12.3 shows for it: the expectations are those of its own tests
//! (`tests/components/hue/test_{light_v2,sensor_v2,binary_sensor,scene,event}.py`).

use super::house::House;
use super::support::TestResult;
use serde_json::{Value, json};

/// Everything the bridge knows.
fn recorded() -> serde_json::Result<Vec<Value>> {
    let text = include_str!("../../../tests/recordings/home-assistant/devices/v2_resources.json");
    serde_json::from_str(text)
}

/// The home has `expected` of `entity_id`: its state, and these attributes.
fn is_so(house: &House, entity_id: &str, state: &str, expected: &Value) -> TestResult {
    let shown = house.state(entity_id)?;
    assert_eq!(shown.state, state, "{entity_id}");
    for (name, value) in expected.as_object().ok_or("no attributes")? {
        assert_eq!(
            shown.attributes.get(name),
            Some(value),
            "{entity_id} {name}"
        );
    }
    Ok(())
}

/// `test_lights`
#[tokio::test]
async fn the_lamps_are_as_home_assistant_shows_them() -> TestResult {
    let house = House::start(recorded()?).await?;
    is_so(
        &house,
        "light.hue_light_with_color_and_color_temperature_1",
        "on",
        &json!({
            "friendly_name": "Hue light with color and color temperature 1",
            "brightness": 119, "mode": "normal", "color_mode": "xy",
            "supported_color_modes": ["color_temp", "xy"], "xy_color": [0.5614, 0.4058],
            "max_color_temp_kelvin": 6535, "min_color_temp_kelvin": 2000,
            "dynamics": "dynamic_palette", "effect": "off",
            "effect_list": ["off", "candle", "fire"],
        }),
    )?;
    is_so(
        &house,
        "light.hue_light_with_color_temperature_only",
        "off",
        &json!({
            "friendly_name": "Hue light with color temperature only", "mode": "normal",
            "supported_color_modes": ["color_temp"], "max_color_temp_kelvin": 6535,
            "min_color_temp_kelvin": 2202, "dynamics": "none",
            "effect_list": ["off", "candle", "sunrise"],
        }),
    )?;
    is_so(
        &house,
        "light.hue_light_with_color_only",
        "on",
        &json!({
            "friendly_name": "Hue light with color only", "brightness": 128, "mode": "normal",
            "supported_color_modes": ["xy"], "color_mode": "xy", "dynamics": "dynamic_palette",
        }),
    )?;
    is_so(
        &house,
        "light.hue_on_off_light",
        "off",
        &json!({
            "friendly_name": "Hue on/off light", "mode": "normal",
            "supported_color_modes": ["onoff"],
        }),
    )?;
    house.stop().await
}

/// `test_grouped_lights`. The bridge says of the lamps of the room that they are
/// those of the zone; which ones they are stands in the room and in the zone.
#[tokio::test]
async fn a_room_and_a_zone_have_their_own_lamps() -> TestResult {
    let house = House::start(recorded()?).await?;
    is_so(
        &house,
        "light.test_zone",
        "on",
        &json!({
            "friendly_name": "Test Zone", "brightness": 119, "color_mode": "xy",
            "supported_color_modes": ["color_temp", "xy"], "max_color_temp_kelvin": 6535,
            "min_color_temp_kelvin": 2000, "is_hue_group": true, "hue_type": "zone",
            "hue_scenes": ["Dynamic Test Scene"],
            "lights": [
                "Hue light with color and color temperature 1",
                "Hue light with color and color temperature 2",
                "Hue light with color and color temperature gradient",
            ],
            "entity_id": [
                "light.hue_light_with_color_and_color_temperature_1",
                "light.hue_light_with_color_and_color_temperature_2",
                "light.hue_light_with_color_and_color_temperature_gradient",
            ],
        }),
    )?;
    is_so(
        &house,
        "light.test_room",
        "off",
        &json!({
            "friendly_name": "Test Room", "supported_color_modes": ["color_temp"],
            "max_color_temp_kelvin": 6535, "min_color_temp_kelvin": 2202, "is_hue_group": true,
            "hue_type": "room", "hue_scenes": ["Regular Test Scene", "Smart Test Scene"],
            "lights": ["Hue light with color temperature only", "Hue on/off light"],
            "entity_id": ["light.hue_light_with_color_temperature_only", "light.hue_on_off_light"],
        }),
    )?;
    let groups = house.home.states().all(Some("light"));
    let groups = groups
        .iter()
        .filter(|state| state.attributes.contains_key("is_hue_group"));
    assert_eq!(groups.count(), 2);

    // An order for the room goes to the lamps of the room.
    house
        .light("turn_on", json!({ "entity_id": "light.test_room" }))
        .await?;
    let paths: Vec<String> = house
        .bridge
        .commands()
        .into_iter()
        .map(|one| one.path)
        .collect();
    assert_eq!(paths.len(), 1, "{paths:?}");
    let of_the_room = "/grouped_light/e937f8db-2f0e-49a0-936e-027e60e15b34";
    assert!(paths[0].ends_with(of_the_room), "{paths:?}");
    house.stop().await
}

/// `test_sensors` and `test_binary_sensors`. The words behind the names are ours:
/// `Light level` in the place of `Illuminance`.
#[tokio::test]
async fn the_sensors_are_as_home_assistant_shows_them() -> TestResult {
    let house = House::start(recorded()?).await?;
    let measures = |class: &str, unit: &str| {
        json!({
            "device_class": class, "unit_of_measurement": unit, "state_class": "measurement",
        })
    };
    let lux = measures("illuminance", "lx");
    for (id, state, expected) in [
        (
            "sensor.hue_motion_sensor_temperature",
            "18.1",
            measures("temperature", "°C"),
        ),
        ("sensor.hue_motion_sensor_light_level", "63", lux.clone()),
        ("sensor.sensor_group_light_level", "0", lux),
        (
            "sensor.wall_switch_with_2_controls_battery",
            "100",
            measures("battery", "%"),
        ),
        (
            "binary_sensor.hue_motion_sensor_motion",
            "off",
            json!({ "device_class": "motion" }),
        ),
        (
            "binary_sensor.philips_hue_entertainment_area_entertainmentroom_1",
            "off",
            json!({ "device_class": "running" }),
        ),
        (
            "binary_sensor.test_contact_sensor_opening",
            "off",
            json!({ "device_class": "opening" }),
        ),
        (
            "binary_sensor.test_contact_sensor_tamper",
            "off",
            json!({ "device_class": "tamper" }),
        ),
        (
            "binary_sensor.motion_aware_sensor_1",
            "off",
            json!({ "device_class": "motion" }),
        ),
    ] {
        is_so(&house, id, state, &expected)?;
    }
    for (id, name, value) in [
        (
            "sensor.hue_motion_sensor_light_level",
            "light_level",
            json!(18027),
        ),
        (
            "sensor.wall_switch_with_2_controls_battery",
            "battery_state",
            json!("normal"),
        ),
    ] {
        assert_eq!(house.attribute(id, name)?, value, "{id}");
    }
    // As many as there: 7 that measure, 7 that notice and 8 that are pressed.
    for (domain, count) in [("sensor", 7), ("binary_sensor", 7), ("event", 8)] {
        assert_eq!(
            house.home.states().all(Some(domain)).len(),
            count,
            "{domain}"
        );
    }
    house.stop().await
}

/// `test_scene`. When a scene was chosen last is known here from the bridge.
#[tokio::test]
async fn the_scenes_are_as_home_assistant_shows_them() -> TestResult {
    let house = House::start(recorded()?).await?;
    for (id, expected) in [
        (
            "scene.test_zone_dynamic_test_scene",
            json!({
                "friendly_name": "Test Zone Dynamic Test Scene", "group_name": "Test Zone",
                "group_type": "zone", "name": "Dynamic Test Scene",
                "speed": 0.626_984_119_415_283_2, "brightness": 119, "is_dynamic": true,
            }),
        ),
        (
            "scene.test_room_regular_test_scene",
            json!({
                "friendly_name": "Test Room Regular Test Scene", "group_name": "Test Room",
                "group_type": "room", "name": "Regular Test Scene", "speed": 0.5,
                "brightness": 255, "is_dynamic": false,
            }),
        ),
        (
            "scene.test_room_smart_test_scene",
            json!({
                "friendly_name": "Test Room Smart Test Scene", "group_name": "Test Room",
                "group_type": "room", "name": "Smart Test Scene", "active_timeslot_id": 1,
                "active_timeslot_name": "wednesday", "active_scene": "Regular Test Scene",
                "is_active": true,
            }),
        ),
    ] {
        let state = house.state(id)?.state;
        is_so(&house, id, &state, &expected)?;
    }
    assert_eq!(house.home.states().all(Some("scene")).len(), 3);
    house.stop().await
}

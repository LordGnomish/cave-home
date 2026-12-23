// SPDX-License-Identifier: Apache-2.0
//! What a house looks like in the home: which entities, their names and rooms.

use crate::house::{UUID, serial};
use crate::point::AccessPoint;
use crate::support::{House, TestResult, quick};
use cave_home_freeathome::{FreeAtHome, Lang};
use serde_json::{Value, json};

/// Every entity, its state, its name and its room.
#[tokio::test]
async fn everything_is_there_with_its_name_and_its_room() -> TestResult {
    let house = House::start().await?;
    let mut there = Vec::new();
    for state in house.home.states().all(None) {
        let room = house.room(&state.entity_id);
        let name = house.attribute(&state.entity_id, "friendly_name");
        let name = name.as_str().unwrap_or_default().to_owned();
        there.push((state.entity_id, state.state, name, room));
    }
    let there: Vec<_> = there
        .iter()
        .map(|(id, state, name, room)| (&**id, &**state, &**name, &**room))
        .collect();
    let upstairs = "Hall (Upstairs)";
    let downstairs = "Hall (Ground floor)";
    #[rustfmt::skip]
    assert_eq!(there, [
        ("binary_sensor.bath_window", "on", "Bath window", "Bath"),
        ("binary_sensor.boiler_carbon_monoxide", "off", "Boiler Carbon monoxide", "Kitchen"),
        ("binary_sensor.hall_sensor_motion", "off", "Hall sensor Motion", downstairs),
        ("binary_sensor.kitchen_window", "off", "Kitchen window", "Kitchen"),
        ("binary_sensor.landing_sensor_motion", "off", "Landing sensor Motion", upstairs),
        ("binary_sensor.landing_smoke_detector", "off", "Landing smoke detector", upstairs),
        ("binary_sensor.outside_frost", "off", "Outside Frost", "Garden"),
        ("binary_sensor.rain", "off", "Rain", "Garden"),
        ("binary_sensor.sun_bright_light", "off", "Sun Bright light", "Garden"),
        ("binary_sensor.terrace_strong_wind", "off", "Terrace Strong wind", "Garden"),
        ("button.stairs_light", "unknown", "Stairs light", upstairs),
        ("climate.bath_radiator", "off", "Bath radiator", "Bath"),
        ("climate.bedroom_heating", "heat_cool", "Bedroom heating", "Bedroom"),
        ("climate.living_room_heating", "heat_cool", "Living room heating", "Living room"),
        ("cover.bedroom_shutter", "closed", "Bedroom shutter", "Bedroom"),
        ("cover.kitchen_blind", "open", "Kitchen blind", "Kitchen"),
        ("cover.living_room_shutter", "open", "Living room shutter", "Living room"),
        ("cover.roof_window", "open", "Roof window", upstairs),
        ("cover.terrace_awning", "closed", "Terrace awning", "Garden"),
        ("event.bed_wall_switch", "unknown", "Bed Wall switch", "Bedroom"),
        ("event.cellar_stairs_wall_switch", "unknown", "Cellar stairs Wall switch", downstairs),
        ("event.door_bell", "unknown", "Door bell", downstairs),
        ("event.landing_switch_wall_switch", "unknown", "Landing switch Wall switch", upstairs),
        ("event.sink_left_wall_switch", "unknown", "Sink left Wall switch", "Kitchen"),
        ("event.sink_right_wall_switch", "unknown", "Sink right Wall switch", "Kitchen"),
        ("light.bedroom_ceiling", "off", "Bedroom ceiling", "Bedroom"),
        ("light.calisma_lambasi", "off", "Çalışma lambası 💡", upstairs),
        ("light.kitchen_ceiling", "on", "Kitchen ceiling", "Kitchen"),
        ("light.reading_lamp", "on", "Reading lamp", "Living room"),
        ("lock.front_door", "locked", "Front door", downstairs),
        ("sensor.bath_window_window_position", "tilted", "Bath window Window position", "Bath"),
        ("sensor.hall_sensor_brightness", "120.5", "Hall sensor Brightness", downstairs),
        ("sensor.outside_temperature", "4.5", "Outside Temperature", "Garden"),
        ("sensor.sun_brightness", "5400", "Sun Brightness", "Garden"),
        ("sensor.terrace_wind_force", "2", "Terrace Wind force", "Garden"),
        ("sensor.terrace_wind_speed", "3.2", "Terrace Wind speed", "Garden"),
        ("switch.bath_fan", "off", "Bath fan", "Bath"),
        ("switch.coffee_machine", "off", "Coffee machine", "Kitchen"),
        ("switch.garden_pump", "off", "Garden pump", "Garden"),
        ("switch.hall_light", "on", "Hall light", downstairs),
    ]);
    house.stop().await
}

/// A unit in the cellar is one device, and what it switches is all over the
/// house.
#[tokio::test]
async fn a_unit_with_several_outputs_is_one_device() -> TestResult {
    let house = House::start().await?;
    let device = |id: &str| {
        let entity = house.home.entities().get(id)?;
        house.home.devices().get(&entity.device_id?)
    };
    let unit = device("switch.coffee_machine").ok_or("no device")?;
    assert_eq!(
        device("switch.hall_light").map(|other| other.id),
        Some(unit.id.clone())
    );
    assert_eq!(unit.name.as_deref(), Some("Unit in the cellar"));
    assert_eq!(unit.manufacturer.as_deref(), Some("ABB Busch-Jaeger"));
    assert_eq!(unit.serial_number, Some(serial(2)));
    assert_eq!(unit.hw_version.as_deref(), Some("900A"));
    let lamp = device("light.kitchen_ceiling").ok_or("no device")?;
    assert_eq!(lamp.name.as_deref(), Some("Kitchen ceiling"));
    // The devices are in their rooms as well, not only what they do.
    let room = |area_id: Option<String>| house.home.areas().get(&area_id?).map(|area| area.name);
    assert_eq!(room(lamp.area_id).as_deref(), Some("Kitchen"));
    assert_eq!(room(unit.area_id).as_deref(), Some("Kitchen"));
    house.stop().await
}

#[tokio::test]
async fn sensors_and_switches_have_names_in_the_language_of_the_home() -> TestResult {
    for (language, names) in [
        (Lang::De, ["Hall sensor Bewegung", "Bed Wandschalter"]),
        (Lang::Tr, ["Hall sensor Hareket", "Bed Duvar düğmesi"]),
    ] {
        let mut house = House::start().await?;
        house.free_at_home.stop().await;
        let mut config = crate::support::config(&house.point, house.folder.path(), quick());
        config.language = language;
        house.free_at_home = FreeAtHome::start(&config, &house.home)?;
        for (id, name) in ["binary_sensor.hall_sensor_motion", "event.bed_wall_switch"]
            .into_iter()
            .zip(names)
        {
            house.until_has(id, "friendly_name", &json!(name)).await?;
        }
        house.stop().await?;
    }
    Ok(())
}

/// A device can have no name, no channels, or something in it that nobody
/// understands. The others are there all the same.
#[tokio::test]
async fn one_strange_device_does_not_hide_the_others() -> TestResult {
    let mut known = crate::house::house();
    let devices = &mut known[UUID]["devices"];
    devices[serial(1)]["channels"]["ch0000"]["displayName"] = Value::Null;
    devices[serial(1)]["displayName"] = Value::Null;
    devices[serial(5)] = Value::Null;
    devices[serial(6)]["channels"] = json!([1, 2, 3]);
    devices[serial(7)]["channels"]["ch0000"]["outputs"] = json!("nonsense");
    devices[serial(16)]["channels"]["ch0000"]["outputs"]["odp0000"]["value"] = json!("?");
    let house = House::with(AccessPoint::with(known).await?, quick()).await?;
    assert_eq!(house.state("light.abb7f5000001"), "on");
    assert_eq!(house.state("cover.bedroom_shutter"), "");
    assert_eq!(house.state("cover.terrace_awning"), "");
    assert_eq!(house.state("cover.roof_window"), "unknown");
    assert_eq!(house.state("lock.front_door"), "unknown");
    assert_eq!(house.state("cover.kitchen_blind"), "open");
    house.stop().await
}

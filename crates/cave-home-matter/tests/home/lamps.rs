// SPDX-License-Identifier: Apache-2.0
//! A lamp in the home, from the box to the switch at the wall.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory, at};
use crate::support::House;
use cave_home_matter::im::Command;
use cave_home_matter::tlv::Value;
use serde_json::json;
use std::time::{Duration, Instant};

const LAMP: &str = "light.example_lamp";

#[tokio::test]
async fn the_digits_from_the_box_bring_a_lamp_into_the_home() -> TestResult {
    let house = House::new().await?;
    let lamp = Device::start(Memory::lamp()?, &house.network).await?;
    let added = house.matter.add(DIGITS).await?;
    // It is there when the answer is.
    assert_eq!(added.name, "Example Lamp");
    assert_eq!(added.entities, [LAMP]);
    assert_eq!(house.state(LAMP).as_deref(), Some("off"));

    house
        .call("light.turn_on", json!({"entity_id": LAMP}))
        .await?;
    house.is(LAMP, "on").await?;
    assert_eq!(lamp.get(at(1, 6, 0)), Some(Value::Bool(true)));
    house
        .call("light.toggle", json!({"entity_id": LAMP}))
        .await?;
    house.is(LAMP, "off").await?;
    Ok(())
}

#[tokio::test]
async fn the_home_knows_what_the_device_is() -> TestResult {
    let (house, _lamp) = House::with(Memory::lamp()?).await?;
    let devices = house.home.devices().list();
    let [device] = devices.as_slice() else {
        return Err(format!("one device, not {devices:?}").into());
    };
    let text = |text: &Option<String>| text.clone().unwrap_or_default();
    assert_eq!(text(&device.name), "Example Lamp");
    assert_eq!(text(&device.manufacturer), "Example Works");
    assert_eq!(text(&device.model), "Example Lamp");
    assert_eq!(text(&device.sw_version), "1.4.0");
    assert_eq!(text(&device.hw_version), "v2");
    assert_eq!(text(&device.serial_number), "SN-0001");
    let names: Vec<_> = device.identifiers.iter().map(|(_, name)| name).collect();
    let [own, serial] = names.as_slice() else {
        return Err(format!("two names, not {names:?}").into());
    };
    assert!(
        own.starts_with("deviceid_") && own.ends_with("-MatterNodeDevice"),
        "{own}"
    );
    assert_eq!(*serial, "serial_SN-0001");
    let entity = house.home.entities().get(LAMP).ok_or("no lamp")?;
    assert_eq!(entity.platform, "matter");
    assert!(
        entity
            .unique_id
            .ends_with("-MatterNodeDevice-1-MatterLight-6-0")
    );
    Ok(())
}

/// Somebody presses the switch at the lamp.
#[tokio::test]
async fn the_home_follows_the_lamp_within_a_second() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    for (is_on, state) in [(true, "on"), (false, "off"), (true, "on")] {
        let begin = Instant::now();
        lamp.set(at(1, 6, 0), Value::Bool(is_on)).await;
        house.is(LAMP, state).await?;
        assert!(begin.elapsed() < Duration::from_secs(1));
    }
    Ok(())
}

#[tokio::test]
async fn brightness_goes_there_and_back() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let on = |brightness: u8| json!({"entity_id": LAMP, "brightness": brightness});
    for brightness in [255, 128, 3, 100] {
        house.call("light.turn_on", on(brightness)).await?;
        house
            .until(|house| house.attribute(LAMP, "brightness") == json!(brightness))
            .await?;
    }
    let level = Command {
        endpoint: 1,
        cluster: 8,
        command: 4,
    };
    let heard = lamp.heard();
    let levels: Vec<_> = heard
        .iter()
        .filter(|(command, _)| *command == level)
        .filter_map(|(_, fields)| fields.get(0)?.number::<u8>())
        .collect();
    // A lamp counts from 1 to 254.
    assert_eq!(levels, [254, 128, 4, 100]);
    Ok(())
}

#[tokio::test]
async fn a_lamp_shows_what_it_can_and_what_it_does() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let modes = json!(["color_temp", "hs", "xy"]);
    assert_eq!(house.attribute(LAMP, "supported_color_modes"), modes);
    assert_eq!(house.attribute(LAMP, "min_color_temp_kelvin"), json!(2000));
    assert_eq!(house.attribute(LAMP, "max_color_temp_kelvin"), json!(6535));
    // A lamp that is off shows nothing.
    assert_eq!(house.attribute(LAMP, "color_mode"), json!(null));
    assert_eq!(house.attribute(LAMP, "brightness"), json!(null));

    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house.is(LAMP, "on").await?;
    assert_eq!(house.attribute(LAMP, "color_mode"), json!("color_temp"));
    assert_eq!(house.attribute(LAMP, "color_temp_kelvin"), json!(4000));
    assert_eq!(house.attribute(LAMP, "brightness"), json!(255));
    assert_eq!(house.attribute(LAMP, "hs_color"), json!(null));

    lamp.set(at(1, 0x300, 0), Value::from(127_u8)).await;
    lamp.set(at(1, 0x300, 1), Value::from(254_u8)).await;
    lamp.set(at(1, 0x300, 8), Value::from(0_u8)).await;
    house
        .until(|house| house.attribute(LAMP, "color_mode") == json!("hs"))
        .await?;
    assert_eq!(house.attribute(LAMP, "hs_color"), json!([180.0, 100.0]));
    assert_eq!(house.attribute(LAMP, "color_temp_kelvin"), json!(null));

    lamp.set(at(1, 0x300, 8), Value::from(1_u8)).await;
    house
        .until(|house| house.attribute(LAMP, "color_mode") == json!("xy"))
        .await?;
    assert_eq!(house.attribute(LAMP, "xy_color"), json!([0.381, 0.377]));
    Ok(())
}

/// The order of the reports is that of what happens at the lamp.
#[tokio::test]
async fn a_lamp_that_blinks_ends_as_it_is() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    for number in 0..30_u8 {
        lamp.set(at(1, 6, 0), Value::Bool(number % 2 == 0)).await;
        lamp.set(at(1, 8, 0), Value::from(number + 1)).await;
    }
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house
        .until(|house| house.attribute(LAMP, "brightness") == json!(29))
        .await?;
    assert_eq!(house.state(LAMP).as_deref(), Some("on"));
    Ok(())
}

/// The numbers of devices for tests are all the same, so they say nothing.
#[tokio::test]
async fn the_number_of_a_test_device_is_no_name() -> TestResult {
    let mut memory = Memory::lamp()?;
    let number = Value::from("TEST-SN");
    memory.attributes.insert(at(0, 0x28, 15), number);
    let (house, _lamp) = House::with(memory).await?;
    let devices = house.home.devices().list();
    let names: Vec<_> = devices.iter().map(|one| one.identifiers.len()).collect();
    assert_eq!(names, [1]);
    Ok(())
}

/// A lamp whose lowest level is its highest one says nothing about its levels.
#[tokio::test]
async fn levels_that_make_no_sense_do_not_count() -> TestResult {
    let mut memory = Memory::lamp()?;
    memory.attributes.insert(at(1, 8, 2), Value::from(254_u8));
    memory.attributes.insert(at(1, 8, 0), Value::from(128_u8));
    memory.attributes.insert(at(1, 6, 0), Value::Bool(true));
    let (house, lamp) = House::with(memory).await?;
    assert_eq!(house.attribute(LAMP, "brightness"), json!(128));
    let on = json!({"entity_id": LAMP, "brightness": 1});
    house.call("light.turn_on", on).await?;
    let (_, fields) = lamp.heard().pop().ok_or("nothing")?;
    assert_eq!(fields.get(0).and_then(Value::number), Some(2_u8));
    Ok(())
}

#[tokio::test]
async fn a_lamp_that_does_not_know_its_colour_says_so() -> TestResult {
    let mut memory = Memory::lamp()?;
    memory.attributes.insert(at(1, 6, 0), Value::Bool(true));
    let (house, lamp) = House::with(memory).await?;
    lamp.set(at(1, 0x300, 7), Value::Null).await;
    house
        .until(|house| house.attribute(LAMP, "color_temp_kelvin") == json!(null))
        .await?;
    assert_eq!(house.attribute(LAMP, "color_mode"), json!("color_temp"));
    for value in [Value::Null, Value::from(9_u8)] {
        lamp.set(at(1, 0x300, 8), Value::from(1_u8)).await;
        house
            .until(|house| house.attribute(LAMP, "color_mode") == json!("xy"))
            .await?;
        lamp.set(at(1, 0x300, 8), value).await;
        house
            .until(|house| house.attribute(LAMP, "color_mode") == json!("unknown"))
            .await?;
    }
    lamp.set(at(1, 6, 0), Value::Bool(false)).await;
    house.is(LAMP, "off").await?;
    assert_eq!(house.attribute(LAMP, "color_mode"), json!(null));
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! What the different kinds of devices are in the home: domains, classes, units
//! and names as Home Assistant 2026.5.2 has them (`components/matter`).

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory, at};
use crate::support::House;
use cave_home_matter::home::Language;
use cave_home_matter::tlv::Value;
use serde_json::json;

fn plain() -> TestResult<Memory> {
    Memory::new(0xFFF1, 0x8000)
}

const fn signed(number: i64) -> Value {
    Value::Signed(number)
}

/// Every entity of a home, its state, its class and its unit.
fn shown(house: &House) -> Vec<(String, String, String, String)> {
    let text = |id: &str, name: &str| {
        let value = house.attribute(id, name);
        value.as_str().unwrap_or_default().to_owned()
    };
    let one = |id: String| {
        let state = house.state(&id).unwrap_or_default();
        let (class, unit) = (text(&id, "device_class"), text(&id, "unit_of_measurement"));
        (id, state, class, unit)
    };
    house.entities().into_iter().map(one).collect()
}

fn expected(all: &[(&str, &str, &str, &str)]) -> Vec<(String, String, String, String)> {
    let one = |(id, state, class, unit): &(&str, &str, &str, &str)| {
        (
            (*id).into(),
            (*state).into(),
            (*class).into(),
            (*unit).into(),
        )
    };
    all.iter().map(one).collect()
}

#[tokio::test]
async fn sensors_have_the_units_of_a_household() -> TestResult {
    let sensors = plain()?
        .with(1, &[0x0302], [(0x402, 0, signed(-450))])
        .with(2, &[0x0307], [(0x405, 0, Value::from(4525_u16))])
        .with(3, &[0x0106], [(0x400, 0, Value::from(20_001_u16))])
        .with(4, &[0x0011], [(0x2F, 12, Value::from(175_u8))]);
    let (house, _device) = House::with(sensors).await?;
    assert_eq!(
        shown(&house),
        expected(&[
            ("sensor.example_lamp_battery", "87", "battery", "%"),
            ("sensor.example_lamp_humidity", "45.25", "humidity", "%"),
            (
                "sensor.example_lamp_illuminance",
                "100.0",
                "illuminance",
                "lx"
            ),
            (
                "sensor.example_lamp_temperature",
                "-4.5",
                "temperature",
                "°C"
            ),
        ])
    );
    let class = house.attribute("sensor.example_lamp_temperature", "state_class");
    assert_eq!(class, json!("measurement"));
    let name = house.attribute("sensor.example_lamp_temperature", "friendly_name");
    assert_eq!(name, json!("Example Lamp Temperature"));
    Ok(())
}

#[tokio::test]
async fn a_plug_measures_power_and_energy() -> TestResult {
    let energy = Value::structure([(0, Some(signed(12_345_678)))]);
    let plug = plain()?
        .with(1, &[0x010A], [(6, 0, Value::Bool(true))])
        .with(
            2,
            &[0x0510],
            [
                (0x90, 8, signed(41_250)),
                (0x90, 4, signed(230_100)),
                (0x90, 5, signed(180)),
                (0x91, 1, energy),
            ],
        );
    let (house, device) = House::with(plug).await?;
    assert_eq!(
        shown(&house),
        expected(&[
            ("sensor.example_lamp_active_current", "0.18", "current", "A"),
            ("sensor.example_lamp_energy", "12.345678", "energy", "kWh"),
            ("sensor.example_lamp_power", "41.25", "power", "W"),
            ("sensor.example_lamp_voltage", "230.1", "voltage", "V"),
            ("switch.example_lamp", "on", "outlet", ""),
        ])
    );
    let class = house.attribute("sensor.example_lamp_energy", "state_class");
    assert_eq!(class, json!("total_increasing"));
    device.set(at(2, 0x90, 8), signed(-500)).await;
    house.is("sensor.example_lamp_power", "-0.5").await?;
    // What it cannot measure at the moment is not known.
    device.set(at(2, 0x90, 8), Value::Null).await;
    house.is("sensor.example_lamp_power", "unknown").await?;
    house
        .call(
            "switch.turn_off",
            json!({"entity_id": "switch.example_lamp"}),
        )
        .await?;
    house.is("switch.example_lamp", "off").await?;
    Ok(())
}

#[tokio::test]
async fn doors_and_movement_are_on_and_off() -> TestResult {
    let sensors = plain()?
        .with(1, &[0x0015], [(0x45, 0, Value::Bool(true))])
        .with(2, &[0x0107], [(0x406, 0, Value::from(1_u8))])
        .with(3, &[0x0043], [(0x45, 0, Value::Bool(false))])
        .with(4, &[0x0044], [(0x45, 0, Value::Bool(true))]);
    let (house, device) = House::with(sensors).await?;
    // The three of them have one attribute in common, which tells them apart by
    // their number only where they are the same thing.
    assert_eq!(
        shown(&house),
        expected(&[
            // Contact is a door that is closed.
            ("binary_sensor.example_lamp_door_1", "off", "door", ""),
            (
                "binary_sensor.example_lamp_occupancy",
                "on",
                "occupancy",
                ""
            ),
            ("binary_sensor.example_lamp_rain_4", "on", "moisture", ""),
            (
                "binary_sensor.example_lamp_water_leak_3",
                "off",
                "moisture",
                ""
            ),
        ])
    );
    // Rain is no leak.
    for (id, danger) in [("rain_4", json!(false)), ("water_leak_3", json!(null))] {
        let id = format!("binary_sensor.example_lamp_{id}");
        assert_eq!(house.attribute(&id, "danger"), danger, "{id}");
    }
    device.set(at(1, 0x45, 0), Value::Bool(false)).await;
    house.is("binary_sensor.example_lamp_door_1", "on").await?;
    device.set(at(2, 0x406, 0), Value::from(0_u8)).await;
    house
        .is("binary_sensor.example_lamp_occupancy", "off")
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_button_says_what_was_done_with_it() -> TestResult {
    let button = plain()?.with(
        1,
        &[0x000F],
        [
            (0x3B, 0, Value::from(2_u8)),
            (0x3B, 1, Value::from(0_u8)),
            (0x3B, 2, Value::from(3_u8)),
            // Momentary, release, long press, several presses.
            (0x3B, 0xFFFC, Value::from(0x1E_u32)),
        ],
    );
    let (house, device) = House::with(button).await?;
    let id = "event.example_lamp_button";
    let types = [
        "multi_press_1",
        "multi_press_2",
        "multi_press_3",
        "long_press",
        "long_release",
    ];
    assert_eq!(house.attribute(id, "event_types"), json!(types));
    assert_eq!(house.attribute(id, "device_class"), json!("button"));
    assert_eq!(house.state(id).as_deref(), Some("unknown"));

    let presses =
        |count: u8| Value::structure([(0, Some(Value::from(1_u8))), (1, Some(Value::from(count)))]);
    // It is pressed, which is no news for a button that counts.
    let down = Value::structure([(0, Some(Value::from(1_u8)))]);
    device.happens(1, 0x3B, 1, down).await;
    assert_eq!(house.state(id).as_deref(), Some("unknown"));
    device.happens(1, 0x3B, 6, presses(2)).await;
    house
        .until(|house| house.attribute(id, "event_type") == json!("multi_press_2"))
        .await?;
    let first = house.state(id).ok_or("no state")?;
    // It has not heard that we know, and that is not a second press.
    device.says_it_again().await;
    assert_eq!(house.state(id), Some(first.clone()));
    // The state is the time, as Home Assistant writes it.
    assert_eq!(first.len(), "2026-12-23T12:00:00.000+00:00".len());
    assert_eq!(house.attribute(id, "totalNumberOfPressesCounted"), json!(2));
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    device.happens(1, 0x3B, 6, presses(2)).await;
    house
        .until(|house| house.state(id).as_ref() != Some(&first))
        .await?;
    Ok(())
}

#[tokio::test]
async fn blinds_are_open_at_a_hundred() -> TestResult {
    let blind = plain()?.with(
        1,
        &[0x0202],
        [
            (0x102, 0, Value::from(0_u8)),
            (0x102, 10, Value::from(0_u8)),
            (0x102, 14, Value::from(2500_u16)),
            (
                0x102,
                0xFFF9,
                Value::Array([0_u8, 1, 2, 5].map(Value::from).into()),
            ),
        ],
    );
    let (house, device) = House::with(blind).await?;
    let id = "cover.example_lamp";
    assert_eq!(house.state(id).as_deref(), Some("open"));
    assert_eq!(house.attribute(id, "current_position"), json!(75));
    assert_eq!(house.attribute(id, "device_class"), json!("shade"));
    assert_eq!(house.attribute(id, "supported_features"), json!(15));
    device.set(at(1, 0x102, 10), Value::from(2_u8)).await;
    house.is(id, "closing").await?;
    device.set(at(1, 0x102, 14), Value::from(10_000_u16)).await;
    device.set(at(1, 0x102, 10), Value::from(0_u8)).await;
    house.is(id, "closed").await?;
    Ok(())
}

#[tokio::test]
async fn a_lock_is_locked_or_not() -> TestResult {
    let lock = plain()?.with(
        1,
        &[0x000A],
        [
            (0x101, 0, Value::from(1_u8)),
            (0x101, 0xFFFC, Value::from(0_u32)),
        ],
    );
    let (house, device) = House::with(lock).await?;
    let id = "lock.example_lamp";
    assert_eq!(house.state(id).as_deref(), Some("locked"));
    device.set(at(1, 0x101, 0), Value::from(2_u8)).await;
    house.is(id, "unlocked").await?;
    device.set(at(1, 0x101, 0), Value::Null).await;
    house.is(id, "unknown").await?;
    // Who has done it.
    device
        .happens(
            1,
            0x101,
            2,
            Value::structure([(1, Some(Value::from(3_u8)))]),
        )
        .await;
    house
        .until(|house| house.attribute(id, "changed_by") == json!("Keypad"))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_thermostat_heats() -> TestResult {
    let thermostat = plain()?.with(
        1,
        &[0x0301],
        [
            (0x201, 0, signed(2050)),
            (0x201, 3, signed(500)),
            (0x201, 4, signed(3000)),
            (0x201, 0x12, signed(2100)),
            (0x201, 0x1C, Value::from(4_u8)),
            (0x201, 0x29, Value::from(1_u16)),
            (0x201, 0xFFFC, Value::from(1_u32)),
        ],
    );
    let (house, device) = House::with(thermostat).await?;
    let id = "climate.example_lamp";
    assert_eq!(house.state(id).as_deref(), Some("heat"));
    for (name, value) in [
        ("current_temperature", json!(20.5)),
        ("temperature", json!(21.0)),
        ("min_temp", json!(5.0)),
        ("max_temp", json!(30.0)),
        ("hvac_modes", json!(["off", "heat"])),
        ("hvac_action", json!("heating")),
    ] {
        assert_eq!(house.attribute(id, name), value, "{name}");
    }
    assert_eq!(
        house.state("sensor.example_lamp_temperature").as_deref(),
        Some("20.5")
    );
    device.set(at(1, 0x201, 0x1C), Value::from(0_u8)).await;
    house.is(id, "off").await?;
    Ok(())
}

/// Two outlets in one plug strip.
#[tokio::test]
async fn two_of_a_kind_have_their_number_in_the_name() -> TestResult {
    let strip = plain()?
        .with(1, &[0x010A], [(6, 0, Value::Bool(false))])
        .with(2, &[0x010A], [(6, 0, Value::Bool(true))]);
    let (house, _device) = House::with(strip).await?;
    let ids = [
        "switch.example_lamp_switch_1",
        "switch.example_lamp_switch_2",
    ];
    assert_eq!(house.entities(), ids);
    let name = house.attribute(ids[1], "friendly_name");
    assert_eq!(name, json!("Example Lamp Switch (2)"));
    Ok(())
}

/// A lamp whose maker calls it something nobody knows is still a lamp.
#[tokio::test]
async fn a_lamp_of_an_unknown_kind_is_known_by_its_colours() -> TestResult {
    let lamp = plain()?
        .with(
            1,
            &[0xFFF1_0001],
            [
                (6, 0, Value::Bool(true)),
                (0x300, 0, Value::from(0_u8)),
                (0x300, 1, Value::from(0_u8)),
            ],
        )
        .with(
            2,
            &[0x0100],
            [(6, 0, Value::Bool(true)), (8, 0, Value::from(9_u8))],
        );
    let (house, _device) = House::with(lamp).await?;
    let ids = ["light.example_lamp_light_1", "light.example_lamp_light_2"];
    assert_eq!(house.entities(), ids);
    // One that says that it can only be switched is believed.
    let modes = house.attribute(ids[1], "supported_color_modes");
    assert_eq!(modes, json!(["onoff"]));
    Ok(())
}

#[tokio::test]
async fn a_part_has_a_name_in_the_language_of_the_home() -> TestResult {
    for (language, name) in [
        (Language::German, "Example Lamp Temperatur"),
        (Language::Turkish, "Example Lamp Sıcaklık"),
    ] {
        let house = House::speaking(language).await?;
        let sensor = plain()?.with(1, &[0x0302], [(0x402, 0, signed(2000))]);
        let _device = Device::start(sensor, &house.network).await?;
        house.matter.add(DIGITS).await?;
        let ids = house.entities();
        let id = ids.first().ok_or("no sensor")?;
        assert_eq!(house.attribute(id, "friendly_name"), json!(name));
    }
    Ok(())
}

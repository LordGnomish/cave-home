// SPDX-License-Identifier: Apache-2.0
//! What the different kinds of devices are in the home: domains, classes, units
//! and names as Home Assistant has them (`components/matter`).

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

/// A contact is what its device is there for, so it is called like that.
#[tokio::test]
async fn a_contact_has_the_name_of_its_device() -> TestResult {
    let closed = || [(0x45, 0, Value::Bool(true))];
    let battery = [(0x2F, 12, Value::from(9_u8)), (0x2F, 14, Value::from(1_u8))];
    let one = plain()?
        .with(1, &[0x15], closed())
        .with(2, &[0x11], battery);
    let (house, _device) = House::with(one).await?;
    // The battery says how full it is, and that it is time for a new one.
    assert_eq!(
        shown(&house),
        expected(&[
            ("binary_sensor.example_lamp", "off", "door", ""),
            ("binary_sensor.example_lamp_battery", "on", "battery", ""),
            ("sensor.example_lamp_battery", "4", "battery", "%"),
        ])
    );
    let two = plain()?
        .with(1, &[0x15], closed())
        .with(2, &[0x15], closed());
    let (house, _device) = House::with(two).await?;
    let ids = [
        "binary_sensor.example_lamp_door_1",
        "binary_sensor.example_lamp_door_2",
    ];
    assert_eq!(house.entities(), ids);
    Ok(())
}

#[tokio::test]
async fn more_sensors_have_the_units_of_a_household() -> TestResult {
    let sensors = plain()?
        .with(1, &[0x0306], [(0x404, 0, Value::Null)])
        .with(2, &[0x0045], [(0x430, 1, Value::from(37_u8))])
        .with(
            3,
            &[0x0510],
            [(0x90, 14, signed(49_980)), (0x90, 17, signed(-9_850))],
        );
    let (house, device) = House::with(sensors).await?;
    assert_eq!(
        shown(&house),
        expected(&[
            ("sensor.example_lamp_flow", "unknown", "", "m³/h"),
            ("sensor.example_lamp_frequency", "49.98", "frequency", "Hz"),
            ("sensor.example_lamp_moisture", "37", "moisture", "%"),
            (
                "sensor.example_lamp_power_factor",
                "-98.5",
                "power_factor",
                "%"
            ),
        ])
    );
    device.set(at(1, 0x404, 0), Value::from(125_u16)).await;
    house.is("sensor.example_lamp_flow", "12.5").await
}

/// Some meters list what they cannot measure. What they have measured before
/// stays.
#[tokio::test]
async fn a_power_nobody_measures_is_not_shown() -> TestResult {
    let plug = plain()?.with(
        1,
        &[0x0510],
        [(0x90, 8, Value::Null), (0x90, 4, Value::Null)],
    );
    let (house, device) = House::with(plug).await?;
    assert_eq!(house.entities(), ["sensor.example_lamp_voltage"]);
    device.set(at(1, 0x90, 8), signed(1000)).await;
    house.is("sensor.example_lamp_power", "1.0").await?;
    device.set(at(1, 0x90, 8), Value::Null).await;
    house.is("sensor.example_lamp_power", "unknown").await
}

/// A sensor for the air says in which unit it measures, and is believed if
/// anybody measures that in this unit.
#[tokio::test]
async fn the_air_is_measured_in_the_unit_of_the_sensor() -> TestResult {
    for (cluster, unit, expected) in [
        (0x40C, None, "ppm"),
        (0x40C, Some(0), "ppm"),
        (0x40C, Some(1), "ppb"),
        (0x40C, Some(2), "ppm"),
        (0x40C, Some(3), "mg/m³"),
        (0x40C, Some(4), "μg/m³"),
        (0x40C, Some(7), "ppm"),
        (0x40D, Some(1), "ppm"),
        (0x42A, Some(3), "μg/m³"),
    ] {
        let unit = unit.map(|unit: u8| (cluster, 8, Value::from(unit)));
        let value = (cluster, 0, Value::Double(2.0));
        let sensor = plain()?.with(1, &[0x2C], unit.into_iter().chain([value]));
        let (house, _device) = House::with(sensor).await?;
        let id = house.entities().pop().ok_or("no sensor")?;
        let shown = house.attribute(&id, "unit_of_measurement");
        assert_eq!(shown, json!(expected), "{cluster:x}");
        assert_eq!(house.state(&id).as_deref(), Some("2.0"));
    }
    Ok(())
}

fn blind(kind: u8, features: u32, more: &[(u32, u16)]) -> TestResult<Memory> {
    let commands = Value::Array([0_u8, 1, 2, 5, 8].map(Value::from).into());
    let blind = plain()?.with(
        1,
        &[0x0202],
        [
            (0x102, 0, Value::from(kind)),
            (0x102, 10, Value::from(0_u8)),
            (0x102, 0xFFF9, commands),
            (0x102, 0xFFFC, Value::from(features)),
        ],
    );
    let more = more
        .iter()
        .map(|(attribute, value)| (at(1, 0x102, *attribute), Value::from(*value)));
    let mut blind = blind;
    blind.attributes.extend(more);
    Ok(blind)
}

#[tokio::test]
async fn a_blind_says_what_it_is() -> TestResult {
    let id = "cover.example_lamp";
    for (kind, class) in [
        (0, json!("shade")),
        (3, json!("shade")),
        (4, json!("curtain")),
        (5, json!("awning")),
        (6, json!("shutter")),
        (7, json!("blind")),
        (8, json!("blind")),
        (9, json!(null)),
        (255, json!(null)),
    ] {
        let (house, _device) = House::with(blind(kind, 5, &[(14, 0)])?).await?;
        assert_eq!(house.attribute(id, "device_class"), class, "{kind}");
        // It takes a command for slats, and has none.
        assert_eq!(house.attribute(id, "supported_features"), json!(15));
    }
    Ok(())
}

/// Some say that they move for as long as nobody moves them again.
#[tokio::test]
async fn a_blind_that_is_where_it_goes_does_not_move() -> TestResult {
    let id = "cover.example_lamp";
    let there = [(14, 3000), (11, 3000), (15, 0), (12, 0)];
    let (house, device) = House::with(blind(8, 0x17, &there)?).await?;
    device.set(at(1, 0x102, 10), Value::from(2_u8)).await;
    device.set(at(1, 0x102, 14), Value::from(4000_u16)).await;
    house.is(id, "closing").await?;
    device.set(at(1, 0x102, 11), Value::from(4000_u16)).await;
    house.is(id, "open").await?;
    device.set(at(1, 0x102, 12), Value::from(5000_u16)).await;
    house.is(id, "closing").await?;
    // Nobody knows, so it is believed.
    device.set(at(1, 0x102, 12), Value::Null).await;
    device.set(at(1, 0x102, 10), Value::from(1_u8)).await;
    house.is(id, "opening").await?;
    // One that does not say where it is, too, and one that does not know its
    // own slats.
    for (features, state) in [(0x03, "closing"), (0x07, "closing"), (0x05, "open")] {
        let mut blind = blind(8, features, &there[..2])?;
        let moves = Value::from(2_u8);
        blind.attributes.insert(at(1, 0x102, 10), moves);
        blind.attributes.insert(at(1, 0x102, 15), Value::Null);
        let (house, _device) = House::with(blind).await?;
        assert_eq!(house.state(id).as_deref(), Some(state), "{features}");
    }
    Ok(())
}

/// It hangs where it is, and only its slats turn.
#[tokio::test]
async fn a_blind_with_slats_and_nothing_else() -> TestResult {
    let id = "cover.example_lamp";
    let (house, device) = House::with(blind(7, 0x12, &[(15, 2500), (14, 0)])?).await?;
    assert_eq!(house.state(id).as_deref(), Some("open"));
    // Open, close, stop and set the slats.
    assert_eq!(house.attribute(id, "supported_features"), json!(240));
    assert_eq!(house.attribute(id, "current_position"), json!(null));
    assert_eq!(house.attribute(id, "current_tilt_position"), json!(75));
    assert_eq!(house.attribute(id, "is_closed"), json!(false));
    assert_eq!(house.attribute(id, "open_tilt_position"), json!(100));
    for (service, command) in [("open", 0), ("close", 1), ("stop", 2)] {
        let data = json!({"entity_id": id});
        house
            .call(&format!("cover.{service}_cover_tilt"), data)
            .await?;
        let heard = device.heard();
        let told = heard.last().map(|(one, _)| (one.cluster, one.command));
        assert_eq!(told, Some((0x102, command)));
    }
    device.set(at(1, 0x102, 15), Value::from(10_000_u16)).await;
    house.is(id, "closed").await?;
    assert_eq!(house.attribute(id, "is_closed"), json!(true));
    Ok(())
}

/// It has a switch for what hangs at it, and says something else in between.
#[tokio::test]
async fn a_module_for_a_shutter_has_no_slats() -> TestResult {
    let id = "cover.example_lamp";
    for (setting, class, features, tilt) in [
        (0_u8, "shutter", 15, json!(null)),
        (1, "blind", 143, json!(100)),
    ] {
        let mut blind = blind(8, 0x17, &[(14, 0), (15, 0)])?;
        let setting = Value::from(setting);
        blind.attributes.insert(at(1, 0x102, 0x1534_0005), setting);
        let (house, _device) = House::with(blind).await?;
        assert_eq!(house.attribute(id, "device_class"), json!(class));
        assert_eq!(house.attribute(id, "supported_features"), json!(features));
        assert_eq!(house.attribute(id, "current_tilt_position"), tilt);
    }
    Ok(())
}

fn thermostat(maker: (u16, u16), features: u32, mode: u8) -> TestResult<Memory> {
    Ok(Memory::new(maker.0, maker.1)?.with(
        1,
        &[0x0301],
        [
            (0x201, 0, signed(2050)),
            (0x201, 0x11, signed(2600)),
            (0x201, 0x12, signed(2100)),
            (0x201, 0x1C, Value::from(mode)),
            (0x201, 0xFFFC, Value::from(features)),
        ],
    ))
}

#[tokio::test]
async fn a_thermostat_rests() -> TestResult {
    let id = "climate.example_lamp";
    let mut memory = thermostat((0xFFF1, 0x8000), 1, 4)?;
    let nothing = Value::from(0_u16);
    memory.attributes.insert(at(1, 0x201, 0x29), nothing);
    memory.attributes.insert(at(1, 6, 0), Value::Bool(true));
    let (house, device) = House::with(memory).await?;
    let action = |house: &House| house.attribute(id, "hvac_action");
    assert_eq!(action(&house), json!("idle"));
    assert_eq!(house.attribute(id, "temperature_unit"), json!("°C"));
    device.set(at(1, 0x201, 0x1C), Value::from(0_u8)).await;
    house.is(id, "off").await?;
    assert_eq!(action(&house), json!("off"));
    // Without power it does nothing at all.
    device.set(at(1, 6, 0), Value::Bool(false)).await;
    house.until(|house| action(house) == json!(null)).await
}

/// What Matter has no word for, Home Assistant knows by the numbers of the
/// maker and the product (`climate.py`).
#[tokio::test]
async fn some_thermostats_can_do_more_or_less_than_they_say() -> TestResult {
    let id = "climate.example_lamp";
    let all = ["off", "heat", "cool", "dry", "fan_only", "heat_cool"];
    for (maker, modes, can) in [
        ((0x1209, 0x8000), json!(all), 385),
        ((0x1209, 0x800E), json!(all), 385),
        (
            (0x1209, 0x800F),
            json!(["off", "heat", "cool", "heat_cool"]),
            387,
        ),
        (
            (0x1209, 0x8015),
            json!(["off", "heat", "cool", "heat_cool"]),
            387,
        ),
        ((0x1209, 0x8029), json!(all), 385),
        ((0x138C, 0x0101), json!(all), 387),
        (
            (0x131A, 0x1000),
            json!(["off", "heat", "cool", "fan_only", "heat_cool"]),
            387,
        ),
    ] {
        let (house, device) = House::with(thermostat(maker, 0x23, 4)?).await?;
        assert_eq!(house.attribute(id, "hvac_modes"), modes, "{maker:x?}");
        assert_eq!(house.attribute(id, "supported_features"), json!(can));
        // In both modes at once it has one goal or two.
        device.set(at(1, 0x201, 0x1C), Value::from(1_u8)).await;
        house.is(id, "heat_cool").await?;
        let (one, two) = if can == 385 {
            (json!(21.0), json!(null))
        } else {
            (json!(null), json!(26.0))
        };
        assert_eq!(house.attribute(id, "temperature"), one, "{maker:x?}");
        assert_eq!(house.attribute(id, "target_temp_high"), two);
        let data = json!({"entity_id": id, "hvac_mode": "dry"});
        let has_dried = house.call("climate.set_hvac_mode", data).await.is_ok();
        assert_eq!(has_dried, modes.to_string().contains("dry"), "{maker:x?}");
        assert_eq!(device.written().len(), usize::from(has_dried));
    }
    Ok(())
}

/// "Away" and "sleep", and what somebody has named himself.
#[tokio::test]
async fn a_thermostat_has_presets() -> TestResult {
    let id = "climate.example_lamp";
    let preset = |handle: u8, scenario: u8, name: Option<&str>| {
        Value::structure([
            (0, Some(Value::Bytes(vec![handle]))),
            (1, Some(Value::from(scenario))),
            (2, name.map(Value::from)),
        ])
    };
    let presets = vec![
        preset(1, 1, None),
        preset(2, 2, Some("Out")),
        preset(3, 6, None),
        preset(4, 254, Some("Cinema")),
        preset(5, 254, None),
        // Of two with one name it is the last one.
        preset(6, 254, Some("Cinema")),
    ];
    let mut memory = thermostat((0xFFF1, 0x8000), 0x101, 4)?;
    memory
        .attributes
        .insert(at(1, 0x201, 0x50), Value::Array(presets));
    let away = Value::Bytes(vec![2]);
    memory.attributes.insert(at(1, 0x201, 0x4E), away);
    let (house, device) = House::with(memory).await?;
    let names = [
        "home",
        "away",
        "going_to_sleep",
        "Cinema",
        "Preset5",
        "none",
    ];
    assert_eq!(house.attribute(id, "preset_modes"), json!(names));
    assert_eq!(house.attribute(id, "preset_mode"), json!("away"));
    assert_eq!(house.attribute(id, "supported_features"), json!(401));
    for (name, handle) in [("Cinema", Some(vec![6])), ("none", None)] {
        let data = json!({"entity_id": id, "preset_mode": name});
        house.call("climate.set_preset_mode", data).await?;
        let (command, fields) = device.heard().pop().ok_or("nothing")?;
        assert_eq!((command.cluster, command.command), (0x201, 6));
        let sent = fields.get(0).and_then(Value::bytes).map(<[u8]>::to_vec);
        assert_eq!(sent, handle);
    }
    // The first of the two can be the one that counts.
    device.set(at(1, 0x201, 0x4E), Value::Bytes(vec![4])).await;
    house
        .until(|house| house.attribute(id, "preset_mode") == json!("Cinema"))
        .await?;
    // One without a name gets a number that no other one has. There are 255 at most,
    // and if none counts it is not one that the device has not numbered.
    let mut many = vec![Value::structure([]); 300];
    many[0] = preset(1, 254, Some("Preset2"));
    device.set(at(1, 0x201, 0x50), Value::Array(many)).await;
    let has = |house: &House| {
        let names = house.attribute(id, "preset_modes");
        let names = names.as_array().cloned().unwrap_or_default();
        let first = names.starts_with(&[json!("Preset2"), json!("Preset3")]);
        first && names.len() == 256
    };
    house.until(has).await?;
    device.set(at(1, 0x201, 0x4E), Value::Null).await;
    house
        .until(|house| house.attribute(id, "preset_mode") == json!("none"))
        .await
}

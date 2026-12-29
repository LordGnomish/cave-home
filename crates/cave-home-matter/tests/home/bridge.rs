// SPDX-License-Identifier: Apache-2.0
//! A bridge has devices behind it that do not speak Matter themselves.

use crate::TestResult;
use crate::device::{Memory, at};
use crate::support::House;
use cave_home_matter::tlv::Value;
use serde_json::json;

/// A lamp behind a bridge.
fn lamp(name: &str, is_on: bool) -> Vec<(u32, u32, Value)> {
    vec![
        (6, 0, Value::Bool(is_on)),
        (0x39, 1, Value::from("Old Works")),
        (0x39, 3, Value::from("Bulb")),
        (0x39, 5, Value::from(name)),
        (0x39, 17, Value::Bool(true)),
        (0x39, 18, Value::from(name)),
    ]
}

fn bridge(lamps: u16) -> TestResult<Memory> {
    let mut memory = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x000E], []);
    memory
        .attributes
        .insert(at(0, 0x28, 5), Value::from("Attic"));
    for number in 0..lamps {
        let name = format!("Lamp {number}");
        memory = memory.with(10 + number, &[0x0100, 0x0013], lamp(&name, number % 2 == 0));
    }
    Ok(memory)
}

#[tokio::test]
async fn each_lamp_behind_a_bridge_is_a_device() -> TestResult {
    let (house, device) = House::with(bridge(3)?).await?;
    assert_eq!(
        house.entities(),
        ["light.lamp_0", "light.lamp_1", "light.lamp_2"]
    );
    assert_eq!(house.state("light.lamp_1").as_deref(), Some("off"));
    let devices = house.home.devices().list();
    let named = |name: &str| {
        let is_it = |device: &&_| {
            let device: &cave_home_hub::DeviceEntry = device;
            device.name.as_deref() == Some(name)
        };
        devices
            .iter()
            .find(is_it)
            .ok_or_else(|| format!("no `{name}`"))
    };
    let lamp = named("Lamp 1")?;
    assert_eq!(lamp.manufacturer.as_deref(), Some("Old Works"));
    house
        .call("light.turn_on", json!({"entity_id": "light.lamp_1"}))
        .await?;
    house.is("light.lamp_1", "on").await?;
    assert_eq!(device.get(at(11, 6, 0)), Some(Value::Bool(true)));
    Ok(())
}

/// The home knows a device by what it has. A bridge that measures something
/// itself is one, and its lamps say that they are behind it.
#[tokio::test]
async fn a_lamp_says_which_bridge_it_is_behind() -> TestResult {
    let warm = [(0x402, 0, Value::Signed(3100))];
    let (house, _device) = House::with(bridge(1)?.with(2, &[0x0302], warm)).await?;
    assert_eq!(
        house.entities(),
        ["light.lamp_0", "sensor.attic_temperature"]
    );
    let devices = house.home.devices().list();
    let named = |name: &str| devices.iter().find(|one| one.name.as_deref() == Some(name));
    let (lamp, attic) = named("Lamp 0").zip(named("Attic")).ok_or("two devices")?;
    assert_eq!(lamp.via_device_id.as_ref(), Some(&attic.id));
    Ok(())
}

/// The answer is too long for one message, and comes in many.
#[tokio::test]
async fn a_bridge_with_many_lamps_is_shown_as_a_whole() -> TestResult {
    let (house, _device) = House::with(bridge(120)?).await?;
    assert_eq!(house.entities().len(), 120);
    Ok(())
}

#[tokio::test]
async fn a_lamp_the_bridge_cannot_reach_is_not_available() -> TestResult {
    let (house, device) = House::with(bridge(2)?).await?;
    device.set(at(10, 0x39, 17), Value::Bool(false)).await;
    house.is("light.lamp_0", "unavailable").await?;
    assert_eq!(house.state("light.lamp_1").as_deref(), Some("off"));
    device.set(at(10, 0x39, 17), Value::Bool(true)).await;
    house.is("light.lamp_0", "on").await?;
    Ok(())
}

#[tokio::test]
async fn a_lamp_that_leaves_the_bridge_leaves_the_home() -> TestResult {
    let (house, device) = House::with(bridge(2)?).await?;
    let parts = |parts: &[u16]| Value::Array(parts.iter().map(|part| Value::from(*part)).collect());
    device.set(at(0, 0x1D, 3), parts(&[1, 10])).await;
    house
        .until(|house| house.entities() == ["light.lamp_0"])
        .await?;
    // Another one comes, with the number of the one that has left.
    for (cluster, attribute, value) in lamp("Lamp X", true) {
        device.set(at(11, cluster, attribute), value).await;
    }
    device.set(at(0, 0x1D, 3), parts(&[1, 10, 11])).await;
    house.is("light.lamp_x", "on").await?;
    Ok(())
}

/// A sensor that is two things at once, behind a bridge: the parts belong to
/// one device.
#[tokio::test]
async fn a_device_of_several_parts_is_one_device() -> TestResult {
    let mut memory = bridge(0)?.with(
        20,
        &[0x0013],
        [
            (0x39, 5, Value::from("Hall")),
            (0x39, 17, Value::Bool(true)),
        ],
    );
    memory = memory
        .with(21, &[0x0302], [(0x402, 0, Value::Signed(2000))])
        .with(22, &[0x0107], [(0x406, 0, Value::from(0_u8))]);
    let parts = Value::Array(vec![Value::from(21_u16), Value::from(22_u16)]);
    memory.attributes.insert(at(20, 0x1D, 3), parts);
    let (house, _device) = House::with(memory).await?;
    assert_eq!(
        house.entities(),
        ["binary_sensor.hall_occupancy", "sensor.hall_temperature"]
    );
    let device = |id: &str| house.home.entities().get(id).and_then(|one| one.device_id);
    assert_eq!(
        device("sensor.hall_temperature"),
        device("binary_sensor.hall_occupancy")
    );
    Ok(())
}

/// The hub was not there when the lamp was taken away from the bridge.
#[tokio::test]
async fn a_lamp_that_has_left_meanwhile_leaves_the_home() -> TestResult {
    let (house, device) = House::with(bridge(2)?).await?;
    assert_eq!(house.entities().len(), 2);
    let (folder, network) = house.stop().await?;
    let parts = [1_u16, 10].map(Value::from).to_vec();
    device.set(at(0, 0x1D, 3), Value::Array(parts)).await;
    let house = House::again(folder, network).await?;
    house
        .until(|house| house.entities() == ["light.lamp_0"])
        .await?;
    assert_eq!(house.home.entities().list().len(), 1);
    Ok(())
}

/// Whoever wants to remove a lamp can see first what goes with it.
#[tokio::test]
async fn a_lamp_goes_with_its_bridge() -> TestResult {
    let (house, device) = House::with(bridge(2)?).await?;
    let found = house.matter.device_of("light.lamp_1").await;
    let found = found.ok_or("nobody knows it")?;
    assert_eq!(found.name, "Attic");
    assert_eq!(found.entities, ["light.lamp_0", "light.lamp_1"]);
    assert!(house.matter.device_of("light.lamp_7").await.is_none());
    // Also when it cannot be reached.
    let (folder, _) = house.stop().await?;
    let network = cave_home_matter::discovery::Network::by_hand();
    drop(device.stop().await?);
    let house = House::again(folder, network).await?;
    let again = house.matter.device_of("light.lamp_1").await;
    let again = again.ok_or("nobody knows it")?;
    assert_eq!((&again.id, &again.entities), (&found.id, &found.entities));
    Ok(())
}

fn numbers(numbers: &[u16]) -> Value {
    Value::Array(numbers.iter().copied().map(Value::from).collect())
}

/// A heat pump behind a bridge: its parts have parts, and all of that is one
/// device. Two of the same are told apart, and only inside of it.
#[tokio::test]
async fn a_part_of_a_part_belongs_to_the_whole() -> TestResult {
    let warm = |degrees| [(0x402, 0, Value::Signed(degrees))];
    let named = |name: &str| [(0x39, 5, Value::from(name)), (0x39, 17, Value::Bool(true))];
    let mut memory = bridge(0)?
        .with(20, &[0x0013], named("Pump"))
        .with(21, &[0x0309], [])
        .with(22, &[0x0302], warm(2000))
        .with(23, &[0x0302], warm(3000))
        .with(30, &[0x0013], named("Porch"))
        .with(31, &[0x0302], warm(500));
    // The endpoints of the bridge list all that is below them, or only what is
    // next.
    for (endpoint, parts) in [
        (1, &[20, 21, 22, 23, 30, 31][..]),
        (20, &[21, 22, 23]),
        (21, &[22, 23]),
        (30, &[31]),
    ] {
        memory
            .attributes
            .insert(at(endpoint, 0x1D, 3), numbers(parts));
    }
    let mut next = memory.clone();
    next.attributes.insert(at(1, 0x1D, 3), numbers(&[20, 30]));
    next.attributes.insert(at(20, 0x1D, 3), numbers(&[21]));
    for memory in [memory, next] {
        let (house, device) = House::with(memory).await?;
        assert_eq!(
            house.entities(),
            [
                "sensor.porch_temperature",
                "sensor.pump_temperature_22",
                "sensor.pump_temperature_23"
            ]
        );
        device.set(at(20, 0x39, 17), Value::Bool(false)).await;
        house
            .is("sensor.pump_temperature_23", "unavailable")
            .await?;
        house
            .is("sensor.pump_temperature_22", "unavailable")
            .await?;
        house.is("sensor.porch_temperature", "5.0").await?;
    }
    Ok(())
}

/// Lists that contradict each other: nobody is a part of himself.
#[tokio::test]
async fn parts_that_have_each_other_do_no_harm() -> TestResult {
    let warm = |degrees| [(0x402, 0, Value::Signed(degrees))];
    let mut memory = Memory::new(0xFFF1, 0x8000)?
        .with(1, &[0x0302], warm(2000))
        .with(2, &[0x0302], warm(3000));
    memory.attributes.insert(at(1, 0x1D, 3), numbers(&[1, 2]));
    memory.attributes.insert(at(2, 0x1D, 3), numbers(&[1, 2]));
    let (house, _device) = House::with(memory).await?;
    let ids = [
        "sensor.example_lamp_temperature_1",
        "sensor.example_lamp_temperature_2",
    ];
    assert_eq!(house.entities(), ids);
    Ok(())
}

/// The number of a lamp that is the one of its bridge says nothing about the
/// lamp, and would make both of them one device.
#[tokio::test]
async fn a_lamp_with_the_number_of_its_bridge_is_still_a_lamp() -> TestResult {
    let warm = [(0x402, 0, Value::Signed(3100))];
    let mut memory = bridge(1)?.with(2, &[0x0302], warm);
    let number = Value::from("SN-0001");
    memory.attributes.insert(at(10, 0x39, 15), number);
    let (house, _device) = House::with(memory).await?;
    let mut devices = house.home.devices().list();
    devices.sort_by(|one, other| one.name.cmp(&other.name));
    let shown: Vec<_> = devices
        .iter()
        .map(|one| (one.name.as_deref(), one.serial_number.as_deref()))
        .collect();
    let expected = [(Some("Attic"), Some("SN-0001")), (Some("Lamp 0"), None)];
    assert_eq!(shown, expected);
    Ok(())
}

/// A bridge knows in which rooms its lamps are.
#[tokio::test]
async fn a_lamp_behind_a_bridge_comes_into_its_room() -> TestResult {
    let list = |name: &str, kind: u8, lamps: &[u16]| {
        Value::structure([
            (0, Some(Value::from(1_u8))),
            (1, Some(Value::from(name))),
            (2, Some(Value::from(kind))),
            (3, Some(numbers(lamps))),
        ])
    };
    let mut memory = bridge(5)?;
    let lists = vec![
        list("Kitchen", 1, &[10, 13]),
        list("Upstairs", 2, &[10, 11, 14]),
        list("Hall", 1, &[12, 13]),
        list(" ", 1, &[11]),
        list("Kitchen", 1, &[10]),
        // Its part is there.
        list("Study", 1, &[20]),
    ];
    memory
        .attributes
        .insert(at(1, 0x25, 1), Value::Array(lists));
    memory.attributes.insert(at(14, 0x1D, 3), numbers(&[20]));
    memory = memory.with(20, &[0x0302], [(0x402, 0, Value::Signed(2000))]);
    let (house, _device) = House::with(memory).await?;
    let areas = house.home.areas().list();
    let room = |name: &str| {
        let devices = house.home.devices().list();
        let device = devices
            .into_iter()
            .find(|one| one.name.as_deref() == Some(name));
        let id = device.and_then(|one| one.area_id);
        let area = areas.iter().find(|one| Some(&one.id) == id.as_ref());
        area.map(|one| one.name.clone())
    };
    let rooms = ["Lamp 0", "Lamp 1", "Lamp 2", "Lamp 3", "Lamp 4"].map(room);
    // One that is in two rooms is in none.
    let expected = [Some("Kitchen"), None, Some("Hall"), None, Some("Study")];
    assert_eq!(rooms, expected.map(|name| name.map(str::to_owned)));
    Ok(())
}

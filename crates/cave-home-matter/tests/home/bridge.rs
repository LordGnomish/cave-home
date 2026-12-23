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

// SPDX-License-Identifier: Apache-2.0
//! What rules and the Portal can call: the services of the home, and those the
//! adapter has for what the home does not know yet.

use crate::TestResult;
use crate::device::{Memory, at};
use crate::support::House;
use cave_home_matter::tlv::Value;
use serde_json::json;

#[tokio::test]
async fn a_colour_can_be_called_for() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    let data = json!({"entity_id": id, "hs_color": [180, 100], "brightness": 255});
    house.call("light.turn_on", data).await?;
    house
        .until(|house| house.attribute(id, "color_mode") == json!("hs"))
        .await?;
    house.is(id, "on").await?;
    assert_eq!(lamp.get(at(1, 0x300, 0)), Some(Value::from(127_u8)));
    let data = json!({"entity_id": [id], "color_temp_kelvin": 2700});
    house.call("light.turn_on", data).await?;
    house
        .until(|house| house.attribute(id, "color_temp_kelvin") == json!(2702))
        .await?;
    // The home knows how to say this one to the lamp.
    let data = json!({"entity_id": id, "color_name": "blue"});
    house.call("light.turn_on", data).await?;
    house
        .until(|_| lamp.get(at(1, 0x300, 0)) == Some(Value::from(169_u8)))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_call_that_makes_no_sense_reaches_nobody() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    for (service, data) in [
        ("matter.lock", json!({})),
        ("matter.lock", json!({"entity_id": id, "colour": "red"})),
        (
            "matter.set_temperature",
            json!({"entity_id": id, "temperature": 101}),
        ),
        ("matter.set_temperature", json!({"entity_id": id})),
        ("matter.set_hvac_mode", json!({"entity_id": id})),
        (
            "matter.set_hvac_mode",
            json!({"entity_id": id, "hvac_mode": 1}),
        ),
        (
            "matter.set_temperature",
            json!({"entity_id": id, "temperature": "warm"}),
        ),
        ("matter.lock", json!({"entity_id": 7})),
        // It is a lamp.
        ("matter.lock", json!({"entity_id": id})),
        ("matter.lock", json!({"entity_id": "lock.nobody"})),
    ] {
        assert!(
            house.call(service, data.clone()).await.is_err(),
            "{service} {data}"
        );
    }
    assert_eq!(lamp.heard().len(), 0);
    Ok(())
}

#[tokio::test]
async fn blinds_locks_and_thermostats_have_services() -> TestResult {
    let all = Memory::new(0xFFF1, 0x8000)?
        .with(
            1,
            &[0x0202],
            [
                (0x102, 0, Value::from(0_u8)),
                (0x102, 10, Value::from(0_u8)),
                (0x102, 14, Value::from(0_u16)),
                (
                    0x102,
                    0xFFF9,
                    Value::Array([0_u8, 1, 2, 5].map(Value::from).into()),
                ),
            ],
        )
        .with(
            2,
            &[0x000A],
            [
                (0x101, 0, Value::from(2_u8)),
                (0x101, 0xFFFC, Value::from(0_u32)),
            ],
        )
        .with(
            3,
            &[0x0301],
            [
                (0x201, 0, Value::Signed(2050)),
                (0x201, 0x12, Value::Signed(2100)),
                (0x201, 0x1C, Value::from(4_u8)),
                (0x201, 0xFFFC, Value::from(1_u32)),
            ],
        );
    let (house, _device) = House::with(all).await?;
    let (cover, lock, climate) = (
        "cover.example_lamp",
        "lock.example_lamp",
        "climate.example_lamp",
    );
    house
        .call(
            "cover.set_cover_position",
            json!({"entity_id": cover, "position": 0}),
        )
        .await?;
    house.is(cover, "closed").await?;
    house
        .call("cover.open_cover", json!({"entity_id": cover}))
        .await?;
    house.is(cover, "open").await?;
    house
        .call("matter.lock", json!({"entity_id": lock}))
        .await?;
    house.is(lock, "locked").await?;
    let warm = json!({"entity_id": climate, "temperature": 23.5});
    house.call("matter.set_temperature", warm).await?;
    house
        .until(|house| house.attribute(climate, "temperature") == json!(23.5))
        .await?;
    let hot = json!({"entity_id": climate, "temperature": 101});
    let error = house.call("matter.set_temperature", hot).await;
    let error = error.err().ok_or("nobody was told")?.to_string();
    assert!(error.contains("takes -50 to 100"), "{error}");
    let off = json!({"entity_id": climate, "hvac_mode": "off"});
    house.call("matter.set_hvac_mode", off).await?;
    house.is(climate, "off").await?;
    Ok(())
}

#[tokio::test]
async fn the_services_go_with_the_adapter() -> TestResult {
    let house = House::new().await?;
    assert!(house.home.services().has_service("matter", "lock"));
    let home = house.home.clone();
    house.matter.stop().await;
    assert!(!home.services().has_service("matter", "lock"));
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn on_without_any_light_is_off() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house.is(id, "on").await?;
    let data = json!({"entity_id": id, "brightness": 0});
    house.call("light.turn_on", data).await?;
    house.is(id, "off").await
}

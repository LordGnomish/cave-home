// SPDX-License-Identifier: Apache-2.0
//! What somebody can have a device do.

use crate::TestResult;
use crate::device::{Device, Memory, at};
use crate::support::{House, until};
use cave_home_hub::Command as Asked;
use cave_home_hub::command::{Color, Cover, Percent, TurnOn};
use cave_home_matter::home::Wish;
use cave_home_matter::im::Command;
use cave_home_matter::tlv::Value;
use std::num::NonZeroU8;

/// The last command the device has heard: its cluster, its number, and the
/// numbers in its first fields.
fn last(device: &Device) -> Option<(u32, u32, Vec<i64>)> {
    let (
        Command {
            cluster, command, ..
        },
        fields,
    ) = device.heard().pop()?;
    let numbers = (0..8).map_while(|name| fields.get(name)?.number());
    Some((cluster, command, numbers.collect()))
}

#[tokio::test]
async fn a_lamp_takes_a_colour() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    let with = |color| {
        Asked::TurnOn(TurnOn {
            color: Some(color),
            ..TurnOn::default()
        })
    };
    // First the colour, also of a lamp that is off, then on.
    house.matter.ask(id, with(Color::Hs(180.0, 50.0))).await?;
    house.is(id, "on").await?;
    let heard = lamp.heard();
    let commands: Vec<_> = heard
        .iter()
        .map(|(one, _)| (one.cluster, one.command))
        .collect();
    assert_eq!(commands, [(0x300, 6), (6, 1)]);
    let (_, fields) = heard.first().ok_or("nothing")?;
    let numbers: Vec<u16> = (0..5)
        .filter_map(|name| fields.get(name)?.number())
        .collect();
    assert_eq!(numbers, [127, 127, 0, 1, 1]);

    house.matter.ask(id, with(Color::Kelvin(2700))).await?;
    let sent = lamp.heard();
    let white = sent
        .iter()
        .find(|(one, _)| one.command == 10)
        .ok_or("no white")?;
    assert_eq!(white.1.get(0).and_then(Value::number), Some(370_u16));
    house.matter.ask(id, with(Color::Xy(0.5, 0.25))).await?;
    let sent = lamp.heard();
    let point = sent
        .iter()
        .find(|(one, _)| one.command == 7)
        .ok_or("no colour")?;
    assert_eq!(point.1.get(0).and_then(Value::number), Some(32_768_u16));

    let both = Asked::TurnOn(TurnOn {
        brightness: NonZeroU8::new(128),
        color: Some(Color::Kelvin(4000)),
        ..TurnOn::default()
    });
    house.matter.ask(id, both).await?;
    assert_eq!(
        last(&lamp).map(|(cluster, command, _)| (cluster, command)),
        Some((8, 4))
    );
    Ok(())
}

#[tokio::test]
async fn blinds_go_where_they_are_sent() -> TestResult {
    let blind = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0202],
        [
            (0x102, 0, Value::from(8_u8)),
            (0x102, 10, Value::from(0_u8)),
            (0x102, 14, Value::from(0_u16)),
            (0x102, 15, Value::from(0_u16)),
            (
                0x102,
                0xFFF9,
                Value::Array([0_u8, 1, 2, 5, 8].map(Value::from).into()),
            ),
        ],
    );
    let (house, device) = House::with(blind).await?;
    let id = "cover.example_lamp";
    let part = |part| Percent::new(part).ok_or("more than all of it");
    for (wish, expected) in [
        (Cover::Close, (0x102, 1, vec![])),
        (Cover::Stop, (0x102, 2, vec![])),
        (Cover::Open, (0x102, 0, vec![])),
        (Cover::Position(part(30)?), (0x102, 5, vec![7000])),
        (Cover::TiltPosition(part(100)?), (0x102, 8, vec![0])),
    ] {
        house.matter.ask(id, Asked::Cover(wish)).await?;
        assert_eq!(last(&device), Some(expected), "{wish:?}");
    }
    let tilted = house.matter.ask(id, Asked::Cover(Cover::OpenTilt)).await;
    assert_eq!(tilted, Err(cave_home_hub::ControlError::NotSupported));
    house.is(id, "open").await?;
    assert_eq!(
        house.attribute(id, "current_position"),
        serde_json::json!(30)
    );
    Ok(())
}

/// A command for a door is worth nothing if somebody holds it back: the device
/// takes it only when it was announced.
#[tokio::test]
async fn a_door_is_locked_and_unlocked() -> TestResult {
    let lock = |features: u32| -> TestResult<Memory> {
        Ok(Memory::new(0xFFF1, 0x8000)?.with(
            1,
            &[0x000A],
            [
                (0x101, 0, Value::from(2_u8)),
                (0x101, 0xFFFC, Value::from(features)),
            ],
        ))
    };
    let (house, _device) = House::with(lock(0)?).await?;
    let id = "lock.example_lamp";
    house.matter.ask(id, Wish::Lock).await?;
    house.is(id, "locked").await?;
    house.matter.ask(id, Wish::Unlock).await?;
    house.is(id, "unlocked").await?;
    assert!(house.matter.ask(id, Wish::OpenDoor).await.is_err());

    // One with a latch: to unlock it does not open the door.
    let (house, device) = House::with(lock(0x1000)?).await?;
    assert!(house.matter.ask(id, Wish::Unlock).await.is_err() || last(&device).is_some());
    assert_eq!(last(&device).map(|(_, command, _)| command), Some(0x27));
    house.matter.ask(id, Wish::OpenDoor).await?;
    assert_eq!(last(&device).map(|(_, command, _)| command), Some(1));
    Ok(())
}

#[tokio::test]
async fn a_thermostat_is_set() -> TestResult {
    let thermostat = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0301],
        [
            (0x201, 0, Value::Signed(2050)),
            (0x201, 0x11, Value::Signed(2600)),
            (0x201, 0x12, Value::Signed(2100)),
            (0x201, 0x1C, Value::from(4_u8)),
            (0x201, 0xFFFC, Value::from(3_u32)),
        ],
    );
    let (house, device) = House::with(thermostat).await?;
    let id = "climate.example_lamp";
    house.matter.ask(id, Wish::Temperature(19.5)).await?;
    until(|| device.get(at(1, 0x201, 0x12)) == Some(Value::Signed(1950))).await?;
    house.matter.ask(id, Wish::Mode("cool".into())).await?;
    house.is(id, "cool").await?;
    house
        .until(|house| house.attribute(id, "temperature") == serde_json::json!(26.0))
        .await?;
    house.matter.ask(id, Wish::Temperature(24.0)).await?;
    until(|| device.get(at(1, 0x201, 0x11)) == Some(Value::Signed(2400))).await?;
    assert!(
        house
            .matter
            .ask(id, Wish::Mode("dry".into()))
            .await
            .is_err()
    );
    assert!(
        house
            .matter
            .ask(id, Wish::Temperature(f64::NAN))
            .await
            .is_err()
    );
    assert_eq!(device.written().len(), 3);
    Ok(())
}

#[tokio::test]
async fn whoever_wants_what_a_device_cannot_do_is_told() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    let error = house.matter.ask(id, Wish::Lock).await;
    assert_eq!(error, Err(cave_home_hub::ControlError::NotSupported));
    assert!(house.matter.ask("light.nobody", Asked::OFF).await.is_err());
    assert_eq!(lamp.heard().len(), 0);
    lamp.refuse(6, 1, 0x9C);
    let on = serde_json::json!({"entity_id": id});
    let error = house.call("light.turn_on", on).await;
    let error = error.err().ok_or("it was not done")?.to_string();
    assert!(error.contains(id), "{error}");
    // Nobody has said that it is on.
    assert_eq!(house.state(id).as_deref(), Some("off"));
    Ok(())
}

/// A lamp that does not answer does not hold up the others.
#[tokio::test]
async fn a_command_for_a_lamp_without_power_ends() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    drop(lamp.stop().await?);
    let id = "light.example_lamp";
    house.is(id, "unavailable").await?;
    let begin = std::time::Instant::now();
    let error = house.matter.ask(id, Asked::OFF).await;
    let is_away = matches!(error, Err(cave_home_hub::ControlError::Unreachable(_)));
    assert!(is_away, "{error:?}");
    assert!(begin.elapsed().as_secs() < 15);
    Ok(())
}

/// A white lamp is asked for a colour, and a heater to cool.
#[tokio::test]
async fn nothing_is_sent_that_a_device_does_not_have() -> TestResult {
    let mut white = Memory::lamp()?;
    white
        .attributes
        .insert(at(1, 0x300, 0x400A), Value::from(0x10_u16));
    let (house, lamp) = House::with(white).await?;
    for color in [
        Color::Hs(1.0, 2.0),
        Color::Xy(0.1, 0.2),
        Color::Rgb(1, 2, 3),
    ] {
        let wish = Asked::TurnOn(TurnOn {
            color: Some(color),
            ..TurnOn::default()
        });
        let asked = house.matter.ask("light.example_lamp", wish).await;
        assert_eq!(asked, Err(cave_home_hub::ControlError::NotSupported));
    }
    assert_eq!(lamp.heard().len(), 0);

    let heater = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0301],
        [
            (0x201, 0, Value::Signed(2050)),
            (0x201, 0x12, Value::Signed(2100)),
            (0x201, 0x1C, Value::from(4_u8)),
            (0x201, 0xFFFC, Value::from(1_u32)),
        ],
    );
    let (house, device) = House::with(heater).await?;
    let cool = Wish::Mode("cool".into());
    assert!(
        house
            .matter
            .ask("climate.example_lamp", cool)
            .await
            .is_err()
    );
    // So warm or cold is no room.
    let hot = Wish::Temperature(101.0);
    assert!(house.matter.ask("climate.example_lamp", hot).await.is_err());
    assert_eq!(device.written().len(), 0);
    Ok(())
}

/// 0.1 s is the smallest step there is.
#[tokio::test]
async fn a_lamp_takes_its_time() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    let data = serde_json::json!({
        "entity_id": id, "brightness": 128, "hs_color": [120, 100], "transition": 2.55
    });
    house.call("light.turn_on", data).await?;
    let times: Vec<_> = lamp
        .heard()
        .iter()
        .map(|(one, fields)| {
            let place = if one.cluster == 8 { 1 } else { 2 };
            fields.get(place).and_then(Value::number::<u16>)
        })
        .collect();
    assert_eq!(times, [Some(25), Some(25)]);
    // Off is off, as in Home Assistant.
    let data = serde_json::json!({"entity_id": id, "transition": 5});
    house.call("light.turn_off", data).await?;
    assert_eq!(last(&lamp), Some((6, 0, vec![])));
    Ok(())
}

/// A device whose numbers are those of a lamp with a mistake.
fn flawed() -> TestResult<Memory> {
    let mut memory = Memory::new(4488, 514)?;
    for (name, value) in [(8, "1.0"), (10, "1.0.0")] {
        memory
            .attributes
            .insert(at(0, 0x28, name), Value::from(value));
    }
    Ok(memory)
}

/// `memory` with the lamp of [`Memory::lamp`] in it.
fn with_lamp(mut memory: Memory, types: &[u32]) -> TestResult<Memory> {
    memory = memory.with(1, types, []);
    let lamp = Memory::lamp()?.attributes;
    let lamp = lamp
        .into_iter()
        .filter(|(one, _)| one.endpoint == 1 && one.cluster != 0x1D);
    memory.attributes.extend(lamp);
    Ok(memory)
}

/// Some lamps do not get to the end when they are given time (`light.py`,
/// `TRANSITION_BLOCKLIST`). They get none, and say that they need none.
#[tokio::test]
async fn a_lamp_with_a_known_mistake_changes_at_once() -> TestResult {
    let memory = with_lamp(flawed()?, &[0x010D])?;
    let (house, lamp) = House::with(memory.clone()).await?;
    let id = "light.example_lamp";
    let features = |house: &House| house.attribute(id, "supported_features");
    assert_eq!(features(&house), serde_json::json!(0));
    let slowly = Asked::TurnOn(TurnOn {
        brightness: NonZeroU8::new(255),
        transition: Some(std::time::Duration::from_secs(3)),
        ..TurnOn::default()
    });
    house.matter.ask(id, slowly).await?;
    assert_eq!(last(&lamp), Some((8, 4, vec![254, 0, 0, 0])));
    let (house, _lamp) = House::with(Memory::lamp()?).await?;
    assert_eq!(features(&house), serde_json::json!(32));
    // With other versions of its parts it is as good as any.
    for (name, version) in [(8, "1.1"), (10, "1.0.1")] {
        let mut memory = memory.clone();
        memory
            .attributes
            .insert(at(0, 0x28, name), Value::from(version));
        let (house, _lamp) = House::with(memory).await?;
        assert_eq!(features(&house), serde_json::json!(32), "{version}");
    }
    // The mistake of a bridge is none of the lamps behind it.
    let mut bridge = with_lamp(flawed()?, &[0x010D, 0x0013])?;
    let name = Value::from("Example Lamp");
    bridge.attributes.insert(at(1, 0x39, 5), name);
    let (house, _bridge) = House::with(bridge).await?;
    assert_eq!(features(&house), serde_json::json!(32));
    Ok(())
}

/// It may have a brightness that does nothing, and a blind may not know where
/// it is.
#[tokio::test]
async fn what_can_only_be_switched_is_only_switched() -> TestResult {
    let simple = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0100],
        [(6, 0, Value::Bool(false)), (8, 0, Value::from(254_u8))],
    );
    let (house, lamp) = House::with(simple).await?;
    let id = "light.example_lamp";
    assert_eq!(
        house.attribute(id, "supported_features"),
        serde_json::json!(0)
    );
    let bright = Asked::TurnOn(TurnOn {
        brightness: NonZeroU8::new(9),
        ..TurnOn::default()
    });
    house.matter.ask(id, bright).await?;
    assert_eq!(last(&lamp), Some((6, 1, vec![])));

    let blind = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0202],
        [
            (0x102, 0, Value::from(8_u8)),
            (0x102, 10, Value::from(0_u8)),
            (
                0x102,
                0xFFF9,
                Value::Array([0_u8, 1, 2].map(Value::from).into()),
            ),
        ],
    );
    let (house, blind) = House::with(blind).await?;
    let id = "cover.example_lamp";
    assert_eq!(
        house.attribute(id, "supported_features"),
        serde_json::json!(11)
    );
    let half = Percent::new(50).ok_or("more than all of it")?;
    for wish in [Cover::Position(half), Cover::TiltPosition(half)] {
        let asked = house.matter.ask(id, Asked::Cover(wish)).await;
        assert_eq!(asked, Err(cave_home_hub::ControlError::NotSupported));
    }
    assert_eq!(last(&blind), None);
    Ok(())
}

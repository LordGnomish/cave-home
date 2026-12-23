// SPDX-License-Identifier: Apache-2.0
//! What somebody can have a device do.

use crate::TestResult;
use crate::device::{Device, Memory, at};
use crate::support::{House, until};
use cave_home_matter::home::{Color, Wish};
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
    let with = |color| Wish::On {
        brightness: None,
        color: Some(color),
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

    let both = Wish::On {
        brightness: NonZeroU8::new(128),
        color: Some(Color::Kelvin(4000)),
    };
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
    for (wish, expected) in [
        (Wish::Close, (0x102, 1, vec![])),
        (Wish::Stop, (0x102, 2, vec![])),
        (Wish::Open, (0x102, 0, vec![])),
        (Wish::Position(30), (0x102, 5, vec![7000])),
        (Wish::Tilt(100), (0x102, 8, vec![0])),
    ] {
        house.matter.ask(id, wish.clone()).await?;
        assert_eq!(last(&device), Some(expected), "{wish:?}");
    }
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
    assert!(house.matter.ask("light.nobody", Wish::Off).await.is_err());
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
    let error = house.matter.ask(id, Wish::Off).await;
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
    for color in [Color::Hs(1.0, 2.0), Color::Xy(0.1, 0.2)] {
        let wish = Wish::On {
            brightness: None,
            color: Some(color),
        };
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

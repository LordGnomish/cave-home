// SPDX-License-Identifier: Apache-2.0
//! What somebody can have a device do.

use crate::TestResult;
use crate::device::{Device, Memory, at};
use crate::support::House;
use cave_home_matter::im::Command;
use cave_home_matter::tlv::Value;
use serde_json::json;

const LAMP: &str = "light.example_lamp";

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
    let on = async |name: &str, value: serde_json::Value| {
        let mut data = json!({"entity_id": LAMP});
        data[name] = value;
        house.call("light.turn_on", data).await
    };
    // First the colour, also of a lamp that is off, then on.
    on("hs_color", json!([180, 50])).await?;
    house.is(LAMP, "on").await?;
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

    let first = |command| {
        let heard = lamp.heard();
        let sent = heard.iter().find(|(one, _)| one.command == command);
        sent.and_then(|(_, fields)| fields.get(0)?.number::<u16>())
    };
    on("color_temp_kelvin", json!(2700)).await?;
    assert_eq!(first(10), Some(370));
    on("xy_color", json!([0.5, 0.25])).await?;
    assert_eq!(first(7), Some(32_768));

    let data = json!({"entity_id": LAMP, "brightness": 128, "color_temp_kelvin": 4000});
    house.call("light.turn_on", data).await?;
    let last = last(&lamp).map(|(cluster, command, _)| (cluster, command));
    assert_eq!(last, Some((8, 4)));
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
            (0x102, 0xFFFC, Value::from(0x17_u32)),
        ],
    );
    let (house, device) = House::with(blind).await?;
    let id = "cover.example_lamp";
    for (service, data, expected) in [
        ("close_cover", json!({}), (0x102, 1, vec![])),
        ("stop_cover", json!({}), (0x102, 2, vec![])),
        ("open_cover", json!({}), (0x102, 0, vec![])),
        (
            "set_cover_position",
            json!({"position": 30}),
            (0x102, 5, vec![7000]),
        ),
        (
            "set_cover_tilt_position",
            json!({"tilt_position": 100}),
            (0x102, 8, vec![0]),
        ),
    ] {
        let mut data = data;
        data["entity_id"] = json!(id);
        house.call(&format!("cover.{service}"), data).await?;
        assert_eq!(last(&device), Some(expected), "{service}");
    }
    house
        .until(|house| house.attribute(id, "current_position") == json!(30))
        .await?;
    house.is(id, "open").await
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
    let data = json!({"entity_id": id});
    house.call("lock.lock", data.clone()).await?;
    house.is(id, "locked").await?;
    house.call("lock.unlock", data.clone()).await?;
    house.is(id, "unlocked").await?;
    assert!(house.call("lock.open", data.clone()).await.is_err());

    // One with a latch: to unlock it does not open the door.
    let (house, device) = House::with(lock(0x1000)?).await?;
    house.call("lock.unlock", data.clone()).await?;
    assert_eq!(last(&device), Some((0x101, 0x27, vec![])));
    house.call("lock.open", data).await?;
    assert_eq!(last(&device), Some((0x101, 1, vec![])));
    Ok(())
}

/// A lock can want a code from everybody who is not at the door.
#[tokio::test]
async fn a_lock_gets_the_code_somebody_has_typed() -> TestResult {
    let lock = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x000A],
        [
            (0x101, 0, Value::from(1_u8)),
            (0x101, 0x17, Value::from(8_u8)),
            (0x101, 0x18, Value::from(4_u8)),
            (0x101, 0x33, Value::Bool(true)),
            (0x101, 0xFFFC, Value::from(0x81_u32)),
        ],
    );
    let (house, device) = House::with(lock).await?;
    let id = "lock.example_lamp";
    assert_eq!(house.attribute(id, "code_format"), json!("^\\d{4,8}$"));
    let unlock = async |code: &str| {
        let data = json!({"entity_id": id, "code": code});
        house.call("lock.unlock", data).await
    };
    assert!(unlock("12").await.is_err());
    assert_eq!(last(&device), None);
    unlock("2580").await?;
    let heard = device.heard();
    let (command, fields) = heard.last().ok_or("nothing")?;
    assert_eq!((command.cluster, command.command), (0x101, 1));
    assert_eq!(fields.get(0).and_then(Value::bytes), Some(&b"2580"[..]));
    // It is nobody's business afterwards.
    let state = house.home.states().get(id).ok_or("no lock")?;
    // Times and random numbers can have these digits as well.
    let shown = format!("{} {:?}", state.state, state.attributes);
    assert!(!shown.contains("2580"), "{shown}");
    // One that wants none says so.
    device.set(at(1, 0x101, 0x33), Value::Bool(false)).await;
    house
        .until(|house| house.attribute(id, "code_format") == json!(null))
        .await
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
            (0x201, 0xFFFC, Value::from(0x23_u32)),
        ],
    );
    let (house, device) = House::with(thermostat).await?;
    let id = "climate.example_lamp";
    let set = async |service: &str, data: serde_json::Value| {
        let mut data = data;
        data["entity_id"] = json!(id);
        house.call(&format!("climate.{service}"), data).await
    };
    let written = || {
        let all = device.written();
        let all = all.into_iter();
        all.map(|(one, value)| (one.attribute, value.number::<i32>().unwrap_or(-1)))
            .collect::<Vec<_>>()
    };
    set("set_temperature", json!({"temperature": 19.5})).await?;
    assert_eq!(written(), [(0x12, 1950)]);
    set("set_hvac_mode", json!({"hvac_mode": "cool"})).await?;
    house.is(id, "cool").await?;
    house
        .until(|house| house.attribute(id, "temperature") == json!(26.0))
        .await?;
    set("set_temperature", json!({"temperature": 24.0})).await?;
    assert_eq!(written()[1..], [(0x1C, 3), (0x11, 2400)]);
    // First what it is to do, and then how warm it is to be for that.
    let heat = json!({"temperature": 20.0, "hvac_mode": "heat"});
    set("set_temperature", heat).await?;
    assert_eq!(written()[3..], [(0x1C, 4), (0x12, 2000)]);
    // In between, and it does by itself what that takes.
    let between = json!({
        "target_temp_low": 19, "target_temp_high": 25, "hvac_mode": "heat_cool"
    });
    set("set_temperature", between).await?;
    assert_eq!(written()[5..], [(0x1C, 1), (0x12, 1900), (0x11, 2500)]);
    set("turn_off", json!({})).await?;
    house.is(id, "off").await?;
    set("turn_on", json!({})).await?;
    assert_eq!(written()[8..], [(0x1C, 0), (0x1C, 1)]);
    let cool = json!({"temperature": 23, "hvac_mode": "cool"});
    set("set_temperature", cool).await?;
    assert_eq!(written()[10..], [(0x1C, 3), (0x11, 2300)]);
    Ok(())
}

#[tokio::test]
async fn whoever_wants_what_a_device_cannot_do_is_told() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    lamp.refuse(6, 1, 0x9C);
    let on = json!({"entity_id": LAMP});
    let error = house.call("light.turn_on", on).await;
    let error = error.err().ok_or("it was not done")?.to_string();
    assert!(error.contains("does not want to"), "{error}");
    // The lamp can be reached, and that is not the reason.
    assert!(error.contains("has not done it"), "{error}");
    Ok(())
}

/// The power is away. Whoever wants something is told so, soon.
#[tokio::test]
async fn a_command_for_a_lamp_without_power_ends() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    lamp.stop().await?;
    let off = json!({"entity_id": LAMP});
    let error = house.call("light.turn_off", off).await;
    let error = error.err().ok_or("it was not done")?.to_string();
    assert!(error.contains("not connected to your home"), "{error}");
    house.is(LAMP, "unavailable").await
}

/// A white lamp is asked for a colour, and gets the white that is next to it.
/// A heater is asked to cool.
#[tokio::test]
async fn nothing_is_sent_that_a_device_does_not_have() -> TestResult {
    let mut white = Memory::lamp()?;
    white
        .attributes
        .insert(at(1, 0x300, 0x400A), Value::from(0x10_u16));
    let (house, lamp) = House::with(white).await?;
    let data = json!({"entity_id": LAMP, "hs_color": [30, 40]});
    house.call("light.turn_on", data).await?;
    let heard = lamp.heard();
    let commands: Vec<_> = heard.iter().map(|(one, _)| one.command).collect();
    assert_eq!(commands, [10, 1]);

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
    let id = "climate.example_lamp";
    for (service, data) in [
        (
            "climate.set_hvac_mode",
            json!({"entity_id": id, "hvac_mode": "cool"}),
        ),
        // The home lets a mode through that comes with a temperature.
        (
            "climate.set_temperature",
            json!({"entity_id": id, "temperature": 20, "hvac_mode": "cool"}),
        ),
        (
            "climate.set_temperature",
            json!({"entity_id": id, "temperature": 20, "hvac_mode": "dry"}),
        ),
        (
            "climate.set_temperature",
            json!({"entity_id": id, "temperature": 101}),
        ),
    ] {
        let asked = house.call(service, data.clone()).await;
        assert!(asked.is_err(), "{data}");
    }
    assert_eq!(device.written().len(), 0);
    Ok(())
}

/// 0.1 s is the smallest step there is.
#[tokio::test]
async fn a_lamp_takes_its_time() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let id = "light.example_lamp";
    let data = json!({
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
    let data = json!({"entity_id": id, "transition": 5});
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
    assert_eq!(features(&house), json!(0));
    let slowly = json!({"entity_id": id, "brightness": 255, "transition": 3});
    house.call("light.turn_on", slowly).await?;
    assert_eq!(last(&lamp), Some((8, 4, vec![254, 0, 0, 0])));
    let (house, _lamp) = House::with(Memory::lamp()?).await?;
    assert_eq!(features(&house), json!(32));
    // With other versions of its parts it is as good as any.
    for (name, version) in [(8, "1.1"), (10, "1.0.1")] {
        let mut memory = memory.clone();
        memory
            .attributes
            .insert(at(0, 0x28, name), Value::from(version));
        let (house, _lamp) = House::with(memory).await?;
        assert_eq!(features(&house), json!(32), "{version}");
    }
    // The mistake of a bridge is none of the lamps behind it.
    let mut bridge = with_lamp(flawed()?, &[0x010D, 0x0013])?;
    let name = Value::from("Example Lamp");
    bridge.attributes.insert(at(1, 0x39, 5), name);
    let (house, _bridge) = House::with(bridge).await?;
    assert_eq!(features(&house), json!(32));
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
    assert_eq!(house.attribute(id, "supported_features"), json!(0));
    let bright = json!({"entity_id": id, "brightness": 9});
    house.call("light.turn_on", bright).await?;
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
    assert_eq!(house.attribute(id, "supported_features"), json!(11));
    for (service, name) in [
        ("cover.set_cover_position", "position"),
        ("cover.set_cover_tilt_position", "tilt_position"),
    ] {
        let mut data = json!({"entity_id": id});
        data[name] = json!(50);
        assert!(house.call(service, data).await.is_err(), "{service}");
    }
    assert_eq!(last(&blind), None);
    Ok(())
}

/// To go on is to do what it did last.
#[tokio::test]
async fn a_thermostat_goes_on_as_before() -> TestResult {
    let thermostat = |more: Option<bool>, mode: u8| -> TestResult<Memory> {
        let more = more.map(|is_on| (6, 0, Value::Bool(is_on)));
        let own = [
            (0x201, 0, Value::Signed(2050)),
            (0x201, 0x1C, Value::from(mode)),
            (0x201, 0xFFFC, Value::from(3_u32)),
        ];
        let all = own.into_iter().chain(more);
        Ok(Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0301], all))
    };
    let modes = |device: &Device| {
        let all = device.written().into_iter();
        all.filter_map(|(_, value)| value.number::<u8>())
            .collect::<Vec<_>>()
    };
    let id = "climate.example_lamp";
    let on = json!({"entity_id": id});
    let (house, device) = House::with(thermostat(None, 3)?).await?;
    // It is on, and stays as it is.
    house.call("climate.turn_on", on.clone()).await?;
    assert_eq!(modes(&device), [] as [u8; 0]);
    device.set(at(1, 0x201, 0x1C), Value::from(0_u8)).await;
    house.is(id, "off").await?;
    // Also when it was away in the meantime.
    device.end_sessions().await;
    house.until(|_| device.sessions().1 > 0).await?;
    house.is(id, "off").await?;
    house.call("climate.turn_on", on.clone()).await?;
    assert_eq!(modes(&device), [3]);
    house.is(id, "cool").await?;
    // It dried once, and does not say that it can. That is nothing to go on
    // with.
    device.set(at(1, 0x201, 0x1C), Value::from(8_u8)).await;
    house.is(id, "dry").await?;
    device.set(at(1, 0x201, 0x1C), Value::from(0_u8)).await;
    house.is(id, "off").await?;
    house.call("climate.turn_on", on.clone()).await?;
    assert_eq!(modes(&device), [3, 4]);
    // Nobody knows what it did, so it is what the home chooses.
    let (house, device) = House::with(thermostat(None, 0)?).await?;
    house.call("climate.turn_on", on.clone()).await?;
    assert_eq!(modes(&device), [4]);

    // One with a switch of its own is switched on, and knows the rest.
    let (house, device) = House::with(thermostat(Some(false), 3)?).await?;
    assert_eq!(house.state(id).as_deref(), Some("off"));
    house.call("climate.turn_on", on.clone()).await?;
    assert_eq!(last(&device), Some((6, 1, vec![])));
    assert_eq!(modes(&device), [] as [u8; 0]);
    house.is(id, "cool").await?;
    // Also if it says that it dries, and not that it can.
    for mode in [0, 8] {
        let (house, device) = House::with(thermostat(Some(false), mode)?).await?;
        house.call("climate.turn_on", on.clone()).await?;
        assert_eq!(last(&device), Some((6, 1, vec![])));
        assert_eq!(modes(&device), [4], "{mode}");
    }
    Ok(())
}

/// An air conditioner that sleeps (9) is off for the home, which has no word for that.
/// It can be switched on, and cools again. And a new temperature goes where the home
/// shows it: also while it cools ahead of time (6), or is without power.
#[tokio::test]
async fn a_thermostat_does_what_the_home_shows() -> TestResult {
    let (id, mode) = ("climate.example_lamp", at(1, 0x201, 0x1C));
    let thermostat = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0072],
        [
            (6, 0, Value::Bool(true)),
            (0x201, 0, Value::Signed(2050)),
            (0x201, 0x11, Value::Signed(2600)),
            (0x201, 0x12, Value::Signed(2000)),
            (0x201, 0x1C, Value::from(9_u8)),
            (0x201, 0xFFFC, Value::from(3_u32)),
        ],
    );
    let (house, device) = House::with(thermostat).await?;
    let written = || device.written().pop();
    let on = json!({"entity_id": id});
    house.is(id, "off").await?;
    house.call("climate.turn_on", on.clone()).await?;
    assert_eq!(written(), Some((mode, Value::from(4_u8))));
    house.is(id, "heat").await?;
    for (said, shown) in [(6_u8, "cool"), (9, "off")] {
        device.set(mode, Value::from(said)).await;
        house.is(id, shown).await?;
    }
    house.call("climate.turn_on", on).await?;
    assert_eq!(written(), Some((mode, Value::from(3_u8))));
    house.is(id, "cool").await?;

    let warm = json!({"entity_id": id, "temperature": 24});
    device.set(mode, Value::from(6_u8)).await;
    for (has_power, shown, goal) in [(true, "cool", 0x11), (false, "off", 0x12)] {
        device.set(at(1, 6, 0), Value::Bool(has_power)).await;
        house.is(id, shown).await?;
        house.call("climate.set_temperature", warm.clone()).await?;
        let expected = (at(1, 0x201, goal), Value::Signed(2400));
        assert_eq!(written(), Some(expected), "{shown}");
        let is_shown = |house: &House| house.attribute(id, "temperature") == json!(24.0);
        house.until(is_shown).await?;
    }
    Ok(())
}

/// A bolt that is out does not let the door close.
#[tokio::test]
async fn an_open_door_is_not_locked_and_somebody_is_told() -> TestResult {
    let lock = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x000A],
        [
            (0x101, 0, Value::from(2_u8)),
            (0x101, 3, Value::from(0_u8)),
            (0x101, 0xFFFC, Value::from(0x20_u32)),
        ],
    );
    let (house, device) = House::with(lock).await?;
    let data = json!({"entity_id": "lock.example_lamp"});
    let why = async |service: &str| -> TestResult<String> {
        let told = house.call(service, data.clone()).await;
        Ok(told.err().ok_or("it was done")?.to_string())
    };
    device.refuse(0x101, 0, 1);
    device.refuse(0x101, 1, 1);
    assert!(why("lock.lock").await?.contains("door is open"));
    assert!(why("lock.unlock").await?.contains("does not want to"));
    device.set(at(1, 0x101, 3), Value::from(1_u8)).await;
    let door = "binary_sensor.example_lamp_door";
    house.is(door, "off").await?;
    assert!(why("lock.lock").await?.contains("does not want to"));
    // The lock decides, and not what its contact says.
    device.set(at(1, 0x101, 3), Value::from(0_u8)).await;
    house.is(door, "on").await?;
    device.refuse(0x101, 0, 0);
    house.call("lock.lock", data.clone()).await
}

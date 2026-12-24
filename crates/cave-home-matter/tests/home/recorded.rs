// SPDX-License-Identifier: Apache-2.0
//! Locks that somebody has in a real home: what they have said about themselves
//! (`tests/recordings`), in the home as the program has it, next to what Home
//! Assistant 2026.12.3 shows for the same recording.

use crate::TestResult;
use crate::device::{Device, Memory, NO_ANSWER, at};
use crate::support::House;
use cave_home_matter::im::Command;
use cave_home_matter::tlv::{Tag, Value};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

const AQARA: &str = "aqara_u200";
const SECUYOU: &str = "secuyou_smart_lock";

/// The cluster of a lock.
const LOCKS: u32 = 0x101;

fn read(folder: &str, name: &str) -> TestResult<Json> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings/home-assistant")
        .join(folder)
        .join(format!("{name}.json"));
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// What a device said, as it stands in a recording. The names in a structure are
/// numbers there.
fn said(json: &Json) -> TestResult<Value> {
    Ok(match json {
        Json::Null => Value::Null,
        Json::Bool(truth) => Value::Bool(*truth),
        Json::String(text) => Value::from(text.as_str()),
        Json::Number(number) => match (number.as_u64(), number.as_i64()) {
            (Some(number), _) => Value::Unsigned(number),
            (None, Some(number)) => Value::Signed(number),
            (None, None) => return Err(format!("{number} is no whole number").into()),
        },
        Json::Array(items) => Value::Array(items.iter().map(said).collect::<TestResult<_>>()?),
        Json::Object(fields) => {
            let field = |(name, value): (&String, &Json)| -> TestResult<_> {
                Ok((Tag::Context(name.parse()?), said(value)?))
            };
            Value::Struct(fields.iter().map(field).collect::<TestResult<_>>()?)
        }
    })
}

/// The device of the recording `name`. What it needs to be added to a home is
/// ours: nobody records that.
fn recorded(name: &str) -> TestResult<Memory> {
    let all = read("devices", name)?;
    let all = all.as_object().ok_or("no attributes")?;
    let number = |path: &str| -> TestResult<u16> {
        let number = all.get(path).and_then(Json::as_u64);
        Ok(u16::try_from(number.ok_or("no number")?)?)
    };
    let mut memory = Memory::new(number("0/40/2")?, number("0/40/4")?)?;
    let mut endpoints = BTreeSet::new();
    for (path, value) in all {
        let parts: Vec<u32> = path.split('/').map(str::parse).collect::<Result<_, _>>()?;
        let [endpoint, cluster, attribute] = parts[..] else {
            return Err(format!("`{path}` is no attribute").into());
        };
        let endpoint = u16::try_from(endpoint)?;
        endpoints.insert(endpoint);
        let one = at(endpoint, cluster, attribute);
        memory.attributes.insert(one, said(value)?);
    }
    endpoints.remove(&0);
    let parts = endpoints.into_iter().map(Value::from).collect();
    let parts_of_the_whole = at(0, 0x1D, 3);
    let before = memory.attributes.get(&parts_of_the_whole);
    assert_eq!(before, Some(&Value::Array(parts)), "{name}");
    Ok(memory)
}

/// The commands a device was given: the cluster, the command, and whether a code
/// was with it.
fn told(device: &Device) -> Vec<(u16, u32, u32, bool)> {
    let one = |(command, fields): (Command, Value)| {
        let has_code = fields.get(0).is_some();
        (command.endpoint, command.cluster, command.command, has_code)
    };
    device.heard().into_iter().map(one).collect()
}

/// What Home Assistant shows of these locks and this home does not yet
/// (`parity.manifest.toml`).
const NOT_YET: [&str; 8] = [
    "_actuator",
    "_auto_relock_time",
    "_identify",
    "_one_touch_locking",
    "_operating_mode",
    "_user_code_temporary_disable_time",
    "_wrong_code_limit",
    // Shown as a percentage.
    "binary_sensor.aqara_smart_lock_u200_battery",
];

#[tokio::test]
async fn a_lock_is_as_home_assistant_shows_it() -> TestResult {
    for name in [AQARA, SECUYOU] {
        let (house, _device) = House::with(recorded(name)?).await?;
        let expected = read("shown", name)?;
        let expected = expected.as_object().ok_or("nothing is shown")?;
        for id in house.entities() {
            let state = house.home.states().get(&id).ok_or("no state")?;
            let mut attributes = state.attributes;
            // Home Assistant leaves out what is not there.
            attributes.retain(|_, value| !value.is_null());
            let ours = json!({ "state": state.state, "attributes": attributes });
            assert_eq!(Some(&ours), expected.get(&id), "{id}");
        }
        let ours = house.entities();
        for id in expected.keys().filter(|id| !ours.contains(id)) {
            assert!(NOT_YET.iter().any(|end| id.ends_with(end)), "{id}");
        }
    }
    Ok(())
}

/// An order goes to the lock, and the home says that it is done when the lock
/// does.
#[tokio::test]
async fn it_is_locked_and_unlocked() -> TestResult {
    for (name, id, orders) in [
        (
            AQARA,
            "lock.aqara_smart_lock_u200",
            [("unlock", 1), ("lock", 0)],
        ),
        (
            SECUYOU,
            "lock.secuyou_smart_lock",
            [("lock", 0), ("unlock", 1)],
        ),
    ] {
        let (house, device) = House::with(recorded(name)?).await?;
        for (order, command) in orders {
            house
                .call(&format!("lock.{order}"), json!({ "entity_id": id }))
                .await?;
            house.is(id, &format!("{order}ed")).await?;
            let last = told(&device).pop();
            assert_eq!(last, Some((1, LOCKS, command, false)), "{name}");
        }
        assert_eq!(told(&device).len(), 2, "{name}");
    }
    Ok(())
}

/// Neither of them says that it can pull the latch, so nobody is told to.
#[tokio::test]
async fn a_door_is_not_opened_by_a_lock_that_cannot() -> TestResult {
    for (name, id) in [
        (AQARA, "lock.aqara_smart_lock_u200"),
        (SECUYOU, "lock.secuyou_smart_lock"),
    ] {
        let (house, device) = House::with(recorded(name)?).await?;
        let opened = house.call("lock.open", json!({ "entity_id": id })).await;
        assert!(opened.is_err(), "{name}");
        assert_eq!(told(&device), [], "{name}");
    }
    Ok(())
}

/// The lock says no. Whoever has asked hears that, and the
/// door is shown as it is.
#[tokio::test]
async fn a_lock_that_refuses_stays_as_it_is() -> TestResult {
    // `FAILURE`, and `UNSUPPORTED_ACCESS`.
    for status in [0x01, 0x7E] {
        for (name, id, order, command, state) in [
            (
                AQARA,
                "lock.aqara_smart_lock_u200",
                "lock.unlock",
                1,
                "locked",
            ),
            (
                SECUYOU,
                "lock.secuyou_smart_lock",
                "lock.lock",
                0,
                "unlocked",
            ),
        ] {
            let (house, device) = House::with(recorded(name)?).await?;
            device.refuse(LOCKS, command, status);
            let done = house.call(order, json!({ "entity_id": id })).await;
            assert!(done.is_err(), "{name} {status}");
            assert_eq!(house.state(id).as_deref(), Some(state), "{name} {status}");
            assert!(!told(&device).is_empty(), "{name} {status}");
        }
    }
    Ok(())
}

/// The lock says nothing at all. That is no reason to say that the door is open.
#[tokio::test]
async fn a_lock_that_does_not_answer_stays_as_it_is() -> TestResult {
    let (house, device) = House::with(recorded(AQARA)?).await?;
    let id = "lock.aqara_smart_lock_u200";
    device.refuse(LOCKS, 1, NO_ANSWER);
    let done = house.call("lock.unlock", json!({ "entity_id": id })).await;
    assert!(done.is_err());
    assert_ne!(house.state(id).as_deref(), Some("unlocked"));
    assert_eq!(told(&device).first(), Some(&(1, LOCKS, 1, false)));
    Ok(())
}

/// Somebody turns the key, or the bolt does not get to its end.
#[tokio::test]
async fn what_happens_at_the_door_is_in_the_home() -> TestResult {
    let (house, device) = House::with(recorded(AQARA)?).await?;
    let id = "lock.aqara_smart_lock_u200";
    let state = at(1, LOCKS, 0);
    device.set(state, Value::from(2_u8)).await;
    house.is(id, "unlocked").await?;
    let by_hand = Value::structure([(0, Some(Value::from(1_u8))), (1, Some(Value::from(1_u8)))]);
    device.happens(1, LOCKS, 2, by_hand).await;
    house
        .until(|house| house.attribute(id, "changed_by") == json!("Manual"))
        .await?;
    device.set(state, Value::from(1_u8)).await;
    house.is(id, "locked").await?;
    // Not fully locked is never shown as locked.
    device.set(state, Value::from(0_u8)).await;
    house.is(id, "unlocked").await?;
    device.set(state, Value::Null).await;
    house.is(id, "unknown").await
}

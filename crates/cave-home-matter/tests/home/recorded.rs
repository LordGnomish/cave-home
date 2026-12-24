// SPDX-License-Identifier: Apache-2.0
//! What a real lock has said.
//!
//! The values come from the test data of Home Assistant 2026.12.3 (Apache-2.0),
//! `tests/components/matter/fixtures/nodes/aqara_u200.json` in
//! <https://github.com/home-assistant/core>. Left out is what the home does not
//! ask a lock for: its networks, its certificates and its serial number.

use crate::TestResult;
use crate::device::Memory;
use crate::support::House;
use cave_home_matter::im::Command;
use cave_home_matter::tlv::Value;
use serde_json::json;

const LOCK: &str = "lock.aqara_smart_lock_u200";

/// Endpoint 1 is the lock, and endpoint 2 its battery.
fn aqara_u200() -> TestResult<Memory> {
    let small = |value: u8| Value::from(value);
    let wide = |value: u16| Value::from(value);
    let lock = [
        (0, small(1)),
        (1, small(9)),
        (2, Value::Bool(false)),
        (17, wide(10)),
        (18, wide(15)),
        (19, wide(15)),
        (20, small(1)),
        (21, small(1)),
        (22, small(1)),
        (23, small(8)),
        (24, small(4)),
        (25, small(74)),
        (26, small(10)),
        (27, small(1)),
        (28, small(15)),
        (37, small(0)),
        (38, wide(65526)),
        (41, Value::Bool(false)),
        (48, small(10)),
        (49, small(60)),
        (51, Value::Bool(false)),
        (65532, wide(387)),
        (65533, small(7)),
    ];
    let battery = [
        (0, small(1)),
        (1, small(0)),
        (2, Value::from("Rechargeable Battery")),
        (11, wide(7400)),
        (12, small(80)),
        (14, small(0)),
        (15, Value::Bool(false)),
        (16, small(3)),
        (31, Value::Array(vec![])),
        (65532, small(2)),
        (65533, small(1)),
    ];
    let in_cluster = |cluster| move |(number, value)| (cluster, number, value);
    let mut memory = Memory::new(0xFFF1, 0x8000)?
        .with(1, &[0x000A], lock.map(in_cluster(0x101)))
        .with(2, &[0x0011], battery.map(in_cluster(0x2F)));
    for (at, value) in &mut memory.attributes {
        match (at.endpoint, at.cluster, at.attribute) {
            (0, 0x28, 1) => *value = Value::from("Aqara"),
            (0, 0x28, 3) => *value = Value::from("Aqara Smart Lock U200"),
            _ => {}
        }
    }
    Ok(memory)
}

/// It knows codes for its keypad, and says that nobody needs one from here.
#[tokio::test]
async fn an_aqara_u200_is_locked_and_opens_without_a_code() -> TestResult {
    let (house, device) = House::with(aqara_u200()?).await?;
    assert_eq!(house.state(LOCK).as_deref(), Some("locked"));
    assert_eq!(house.attribute(LOCK, "code_format"), json!(null));
    let battery = "sensor.aqara_smart_lock_u200_battery";
    assert_eq!(house.state(battery).as_deref(), Some("40"));

    let lock = json!({"entity_id": LOCK});
    house.call("lock.unlock", lock.clone()).await?;
    house.is(LOCK, "unlocked").await?;
    house.call("lock.lock", lock).await?;
    house.is(LOCK, "locked").await?;
    let told = |command| Command {
        endpoint: 1,
        cluster: 0x101,
        command,
    };
    // 1 unlocks, 0 locks, and there is no code with them.
    let heard = device.heard();
    let names: Vec<Command> = heard.iter().map(|(command, _)| *command).collect();
    assert_eq!(names, [told(1), told(0)]);
    assert!(heard.iter().all(|(_, fields)| fields.get(0).is_none()));
    Ok(())
}

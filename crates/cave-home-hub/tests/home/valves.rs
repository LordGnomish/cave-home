// SPDX-License-Identifier: Apache-2.0
//! The services of `valve` (`components/valve/__init__.py` of Home Assistant
//! 2026.5.2).

use crate::support::{OneDevice, TestError, TestResult};
use cave_home_hub::command::{Command, Percent, Valve};
use cave_home_hub::feature::valve::{CLOSE, OPEN, SET_POSITION, STOP};
use serde_json::{Value, json};

fn position(value: u8) -> Result<Valve, TestError> {
    let percent = Percent::new(value).ok_or("too much")?;
    Ok(Valve::Position(percent))
}

fn can(features: u32) -> Value {
    json!({ "supported_features": features })
}

#[tokio::test]
async fn a_valve_opens_closes_and_stops() -> TestResult {
    let mut valve = OneDevice::new("valve")?;
    let nothing = json!({});
    // One that knows positions is told one, and no other word.
    for (features, service, data, expected) in [
        (OPEN, "open_valve", &nothing, Valve::Open),
        (CLOSE, "close_valve", &nothing, Valve::Close),
        (STOP, "stop_valve", &nothing, Valve::Stop),
        (OPEN | SET_POSITION, "open_valve", &nothing, position(100)?),
        (CLOSE | SET_POSITION, "close_valve", &nothing, position(0)?),
        (
            SET_POSITION,
            "set_valve_position",
            &json!({ "position": "35" }),
            position(35)?,
        ),
    ] {
        valve.says("open", &can(features))?;
        let command = valve.asks(service, data).await?;
        assert_eq!(command, Command::Valve(expected), "{service} {features}");
        for all_but_it in [can(15 & !features), nothing.clone()] {
            valve.says("open", &all_but_it)?;
            let needs_more = features & SET_POSITION != 0 && service != "set_valve_position";
            if needs_more {
                valve.says("open", &can(SET_POSITION))?;
            }
            let said = valve.refuses(service, data).await?;
            assert!(
                said.contains("the device cannot do that"),
                "{service}: {said}"
            );
        }
    }
    valve.says("open", &can(SET_POSITION))?;
    for (data, why) in [
        (json!({}), "needs a `position`"),
        (json!({ "position": 101 }), "0 to 100 for `position`"),
    ] {
        let said = valve.refuses("set_valve_position", &data).await?;
        assert!(said.contains(why), "{data}: {said}");
    }
    Ok(())
}

/// What moves stops, if it can, and turns back the next time.
#[tokio::test]
async fn a_toggle_turns_a_valve_the_other_way() -> TestResult {
    let mut valve = OneDevice::new("valve")?;
    let (both, all) = (OPEN | CLOSE, OPEN | CLOSE | STOP);
    for (features, states, expected) in [
        (both, &["closed"][..], Valve::Open),
        (both, &["open"], Valve::Close),
        (all, &["opening"], Valve::Stop),
        (all, &["closing"], Valve::Stop),
        (both, &["opening"], Valve::Close),
        (both, &["closing"], Valve::Open),
        // It has stopped half way.
        (all, &["closing", "open"], Valve::Open),
        // Also if it was closed in between, other than a cover.
        (all, &["closing", "closed", "open"], Valve::Open),
        (all, &["opening", "open"], Valve::Close),
        (both | SET_POSITION, &["closed"], position(100)?),
        (both | SET_POSITION, &["open"], position(0)?),
    ] {
        // From the beginning, as if it had never moved.
        valve.says("opening", &can(features))?;
        for state in states {
            valve.says(state, &can(features))?;
        }
        let command = valve.asks("toggle", &json!({})).await?;
        assert_eq!(command, Command::Valve(expected), "{features} {states:?}");
    }
    for features in [OPEN, CLOSE, STOP | SET_POSITION] {
        valve.says("open", &can(features))?;
        valve.refuses("toggle", &json!({})).await?;
    }
    Ok(())
}

/// It is still closed then, and goes on. Whether it is it says itself, or its
/// position does.
#[tokio::test]
async fn a_valve_that_has_just_begun_to_open_is_not_turned_back() -> TestResult {
    let mut valve = OneDevice::new("valve")?;
    for (name, value, expected) in [
        ("is_closed", json!(true), Valve::Open),
        ("is_closed", json!(false), Valve::Close),
        ("current_position", json!(0), Valve::Open),
        ("current_position", json!(1), Valve::Close),
    ] {
        let mut looks = can(OPEN | CLOSE);
        looks[name] = value;
        valve.says("opening", &looks)?;
        let command = valve.asks("toggle", &json!({})).await?;
        assert_eq!(command, Command::Valve(expected), "{looks}");
    }
    Ok(())
}

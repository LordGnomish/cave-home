// SPDX-License-Identifier: Apache-2.0
//! The services of `fan` (`components/fan/__init__.py` and `util/percentage.py`
//! of Home Assistant 2026.5.2).

use crate::support::{OneDevice, TestError, TestResult, add, call, room};
use cave_home_hub::command::{Command, Direction, Fan, Percent};
use cave_home_hub::feature::fan::{
    DIRECTION, OSCILLATE, PRESET_MODE, SET_SPEED, TURN_OFF, TURN_ON,
};
use serde_json::{Value, json};

fn percent(value: u8) -> Result<Percent, TestError> {
    Percent::new(value).ok_or_else(|| "too much".into())
}

/// A fan that can do everything there is.
fn everything() -> Value {
    let can = SET_SPEED | OSCILLATE | DIRECTION | PRESET_MODE | TURN_OFF | TURN_ON;
    json!({ "supported_features": can, "preset_modes": ["breeze", "night"], "percentage": 50 })
}

#[tokio::test]
async fn a_fan_is_switched_and_set() -> TestResult {
    let mut fan = OneDevice::new("fan")?;
    fan.says("on", &everything())?;
    let on = |speed, preset: Option<&str>| Fan::On {
        speed,
        preset: preset.map(str::to_owned),
    };
    for (service, data, expected) in [
        ("turn_on", json!({}), on(None, None)),
        (
            "turn_on",
            json!({ "percentage": "40" }),
            on(Some(percent(40)?), None),
        ),
        (
            "turn_on",
            json!({ "preset_mode": "night" }),
            on(None, Some("night")),
        ),
        (
            "turn_on",
            json!({ "percentage": 10, "preset_mode": "night" }),
            on(Some(percent(10)?), Some("night")),
        ),
        // On with no speed at all is off.
        ("turn_on", json!({ "percentage": 0 }), Fan::Off),
        ("turn_off", json!({}), Fan::Off),
        ("toggle", json!({}), Fan::Off),
        (
            "set_percentage",
            json!({ "percentage": 100 }),
            Fan::Speed(percent(100)?),
        ),
        ("set_percentage", json!({ "percentage": 0 }), Fan::Off),
        (
            "set_preset_mode",
            json!({ "preset_mode": "breeze" }),
            Fan::Preset("breeze".to_owned()),
        ),
        (
            "oscillate",
            json!({ "oscillating": true }),
            Fan::Oscillate(true),
        ),
        (
            "oscillate",
            json!({ "oscillating": "off" }),
            Fan::Oscillate(false),
        ),
        (
            "set_direction",
            json!({ "direction": "forward" }),
            Fan::Direction(Direction::Forward),
        ),
        (
            "set_direction",
            json!({ "direction": "reverse" }),
            Fan::Direction(Direction::Reverse),
        ),
    ] {
        let command = fan.asks(service, &data).await?;
        assert_eq!(command, Command::Fan(expected), "{service} {data}");
    }
    fan.says("off", &everything())?;
    let command = fan.asks("toggle", &json!({})).await?;
    assert_eq!(command, Command::Fan(on(None, None)));
    // One that only goes on and off is not asked for a speed.
    fan.says("off", &json!({ "supported_features": TURN_ON }))?;
    let command = fan.asks("turn_on", &json!({ "percentage": 40 })).await?;
    assert_eq!(command, Command::Fan(on(None, None)));
    Ok(())
}

/// The purifier in the bedroom has a mode for the night. The fan next to it has
/// speeds, the one in the window can go on and off, and neither has any mode:
/// nobody wants them to blow at night.
#[tokio::test]
async fn a_fan_without_modes_is_left_out_of_a_room() -> TestResult {
    let (_scratch, home) = room("bedroom")?;
    let switched = TURN_ON | TURN_OFF;
    let looks =
        json!({ "supported_features": switched | PRESET_MODE, "preset_modes": ["night", "auto"] });
    let (_, mut asked) = add(&home, "fan.purifier", "on", &looks)?;
    let looks = json!({ "supported_features": switched | SET_SPEED, "percentage_step": 25 });
    let (_, mut ceiling) = add(&home, "fan.ceiling", "off", &looks)?;
    let looks = json!({ "supported_features": switched });
    let (_, mut window) = add(&home, "fan.window", "off", &looks)?;
    let night = || Some("night".to_owned());
    for (service, expected) in [
        ("fan.set_preset_mode", Fan::Preset("night".to_owned())),
        (
            "fan.turn_on",
            Fan::On {
                speed: None,
                preset: night(),
            },
        ),
    ] {
        let data = json!({ "area_id": "bedroom", "preset_mode": "night" });
        call(&home, service, data).await?;
        assert_eq!(asked.try_recv()?, Command::Fan(expected), "{service}");
        for id in ["fan.ceiling", "fan.window"] {
            let data = json!({ "entity_id": id, "preset_mode": "night" });
            let answer = call(&home, service, data).await;
            let said = answer.err().map(|error| error.to_string());
            let cannot = format!("{id}: the device cannot do that");
            assert_eq!(said, Some(cannot), "{service}");
        }
    }
    // One that has modes, and not this one, is meant as well.
    let data = json!({ "area_id": "bedroom", "preset_mode": "storm" });
    let answer = call(&home, "fan.set_preset_mode", data).await;
    let said = answer.err().map(|error| error.to_string());
    let modes = "fan.purifier: the device takes `night`, `auto` for `preset_mode`";
    assert_eq!(said.as_deref(), Some(modes));
    for others in [&mut asked, &mut ceiling, &mut window] {
        assert!(others.try_recv().is_err());
    }
    Ok(())
}

/// Up and down go by the speeds the fan has, or by what somebody wants. The
/// answers are those of Home Assistant's functions in Python.
#[tokio::test]
async fn faster_and_slower_go_by_the_speeds_a_fan_has() -> TestResult {
    let mut fan = OneDevice::new("fan")?;
    let speeds = |now: Value, step: Value| json!({ "supported_features": SET_SPEED, "percentage": now, "percentage_step": step });
    for (now, step, wanted, faster, slower) in [
        // Three speeds: 33, 66 and 100.
        (json!(33), json!(100.0 / 3.0), json!({}), 66, 0),
        (json!(66), json!(100.0 / 3.0), json!({}), 100, 33),
        (json!(100), json!(100.0 / 3.0), json!({}), 100, 66),
        (json!(0), json!(100.0 / 3.0), json!({}), 33, 0),
        (json!(null), json!(100.0 / 3.0), json!({}), 33, 0),
        // Between two of them.
        (json!(40), json!(25.0), json!({}), 75, 25),
        // Only one.
        (json!(0), json!(100.0), json!({}), 100, 0),
        (json!(100), json!(100.0), json!({}), 100, 0),
        // As many as there are percent, if the fan does not say, or nonsense.
        (json!(50), json!(null), json!({}), 51, 49),
        (json!(50), json!(1.0), json!({}), 51, 49),
        (json!(50), json!(0), json!({}), 51, 49),
        (json!(50), json!(-25.0), json!({}), 51, 49),
        (
            json!(50),
            json!(25.0),
            json!({ "percentage_step": 7 }),
            57,
            43,
        ),
        (
            json!(95),
            json!(25.0),
            json!({ "percentage_step": 7 }),
            100,
            88,
        ),
        (
            json!(5),
            json!(25.0),
            json!({ "percentage_step": 7 }),
            12,
            0,
        ),
    ] {
        for (service, expected) in [("increase_speed", faster), ("decrease_speed", slower)] {
            fan.says("on", &speeds(now.clone(), step.clone()))?;
            let command = fan.asks(service, &wanted).await?;
            let expected = match expected {
                0 => Fan::Off,
                speed => Fan::Speed(percent(speed)?),
            };
            let case = format!("{service} from {now} by {step} {wanted}");
            assert_eq!(command, Command::Fan(expected), "{case}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn what_a_fan_cannot_do_is_refused() -> TestResult {
    let mut fan = OneDevice::new("fan")?;
    fan.says("on", &everything())?;
    for (service, data, why) in [
        (
            "turn_on",
            json!({ "percentage": 101 }),
            "0 to 100 for `percentage`",
        ),
        (
            "turn_on",
            json!({ "preset_mode": "storm" }),
            "`breeze`, `night` for `preset_mode`",
        ),
        ("turn_off", json!({ "percentage": 1 }), "does not take"),
        ("set_percentage", json!({}), "needs a `percentage`"),
        (
            "set_percentage",
            json!({ "percentage": -1 }),
            "0 to 100 for `percentage`",
        ),
        ("set_preset_mode", json!({}), "needs a `preset_mode`"),
        (
            "set_preset_mode",
            json!({ "preset_mode": "storm" }),
            "`breeze`, `night` for `preset_mode`",
        ),
        (
            "increase_speed",
            json!({ "percentage_step": 101 }),
            "0 to 100 for `percentage_step`",
        ),
        (
            "oscillate",
            json!({ "oscillating": "maybe" }),
            "`true` or `false` for `oscillating`",
        ),
        ("oscillate", json!({}), "needs a `oscillating`"),
        (
            "set_direction",
            json!({ "direction": "up" }),
            "`forward` or `reverse` for `direction`",
        ),
        ("set_direction", json!({}), "needs a `direction`"),
    ] {
        let said = fan.refuses(service, &data).await?;
        assert!(said.contains(why), "{service} {data}: {said}");
    }
    let all = SET_SPEED | OSCILLATE | DIRECTION | PRESET_MODE | TURN_OFF | TURN_ON;
    for (service, data, needs) in [
        ("turn_on", json!({}), TURN_ON),
        ("turn_off", json!({}), TURN_OFF),
        ("toggle", json!({}), TURN_ON | TURN_OFF),
        ("set_percentage", json!({ "percentage": 5 }), SET_SPEED),
        ("increase_speed", json!({}), SET_SPEED),
        ("decrease_speed", json!({}), SET_SPEED),
        ("oscillate", json!({ "oscillating": true }), OSCILLATE),
        (
            "set_direction",
            json!({ "direction": "forward" }),
            DIRECTION,
        ),
        (
            "set_preset_mode",
            json!({ "preset_mode": "a" }),
            PRESET_MODE | SET_SPEED,
        ),
    ] {
        for looks in [json!({ "supported_features": all & !needs }), json!({})] {
            fan.says("on", &looks)?;
            let said = fan.refuses(service, &data).await?;
            assert!(
                said.contains("the device cannot do that"),
                "{service}: {said}"
            );
        }
        // One of them is enough where there are two.
        for bit in (0..6).map(|bit| 1 << bit).filter(|bit| needs & bit != 0) {
            fan.says(
                "on",
                &json!({ "supported_features": bit, "preset_modes": ["a"] }),
            )?;
            fan.asks(service, &data).await?;
        }
    }
    Ok(())
}

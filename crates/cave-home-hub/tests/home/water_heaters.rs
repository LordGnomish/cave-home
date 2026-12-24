// SPDX-License-Identifier: Apache-2.0
//! The services of `water_heater` (`components/water_heater/__init__.py` of
//! Home Assistant 2026.5.2).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::command::{Command, WaterHeater};
use cave_home_hub::feature::water_heater::{AWAY_MODE, ON_OFF, OPERATION_MODE, TARGET_TEMPERATURE};
use serde_json::{Value, json};

/// The hot water of a heat pump, which can do everything there is.
fn everything() -> Value {
    json!({
        "supported_features": ON_OFF | TARGET_TEMPERATURE | OPERATION_MODE | AWAY_MODE,
        "min_temp": 35, "max_temp": 60.5, "operation_list": ["eco", "performance"],
    })
}

#[tokio::test]
async fn a_water_heater_is_set() -> TestResult {
    let mut tank = OneDevice::new("water_heater")?;
    tank.says("eco", &everything())?;
    let warm = |to, mode: Option<&str>| WaterHeater::Temperature {
        to,
        mode: mode.map(str::to_owned),
    };
    for (service, data, expected) in [
        ("turn_on", json!({}), WaterHeater::On),
        ("turn_off", json!({}), WaterHeater::Off),
        (
            "set_temperature",
            json!({ "temperature": 48.5 }),
            warm(48.5, None),
        ),
        // It is the device that has to know what it does with this mode.
        (
            "set_temperature",
            json!({ "temperature": "60.5", "operation_mode": "boost" }),
            warm(60.5, Some("boost")),
        ),
        (
            "set_operation_mode",
            json!({ "operation_mode": "performance" }),
            WaterHeater::Mode("performance".to_owned()),
        ),
        (
            "set_away_mode",
            json!({ "away_mode": "on" }),
            WaterHeater::Away(true),
        ),
        (
            "set_away_mode",
            json!({ "away_mode": false }),
            WaterHeater::Away(false),
        ),
    ] {
        let command = tank.asks(service, &data).await?;
        assert_eq!(command, Command::WaterHeater(expected), "{service} {data}");
    }
    assert!(tank.home.states().is_state(&tank.id, "eco"));
    Ok(())
}

/// Home Assistant does not look at the limits here. Water that is too hot burns
/// somebody, so this home does, and goes by the 60 °C that Home Assistant has
/// (`DEFAULT_MAX_TEMP`) for a device that has not said how hot it can be.
#[tokio::test]
async fn water_is_not_heated_beyond_what_the_device_has_said() -> TestResult {
    let mut tank = OneDevice::new("water_heater")?;
    let can = TARGET_TEMPERATURE;
    for (looks, good, bad) in [
        (
            json!({ "supported_features": can, "min_temp": 35, "max_temp": 60 }),
            vec![35, 60],
            vec![(34, "35 to 60"), (61, "35 to 60")],
        ),
        (
            json!({ "supported_features": can, "max_temp": 60 }),
            vec![0, 60],
            vec![(-1, "0 to 60"), (61, "0 to 60")],
        ),
        (
            json!({ "supported_features": can, "min_temp": 35 }),
            vec![35, 60],
            vec![(34, "35 to 60"), (61, "35 to 60")],
        ),
        // It says that it can be hotter.
        (
            json!({ "supported_features": can, "max_temp": 85 }),
            vec![0, 85],
            vec![(86, "0 to 85")],
        ),
        (
            json!({ "supported_features": can }),
            vec![0, 60],
            vec![(500, "0 to 60")],
        ),
    ] {
        tank.says("eco", &looks)?;
        for degrees in good {
            tank.asks("set_temperature", &json!({ "temperature": degrees }))
                .await?;
        }
        for (degrees, limits) in bad {
            let data = json!({ "temperature": degrees });
            let said = tank.refuses("set_temperature", &data).await?;
            let why = format!("the device takes {limits} for `temperature`");
            assert!(said.contains(&why), "{degrees}: {said}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn what_a_water_heater_cannot_do_is_refused() -> TestResult {
    let mut tank = OneDevice::new("water_heater")?;
    tank.says("eco", &everything())?;
    for (service, data, why) in [
        ("set_temperature", json!({}), "needs a `temperature`"),
        (
            "set_temperature",
            json!({ "operation_mode": "eco" }),
            "needs a `temperature`",
        ),
        (
            "set_operation_mode",
            json!({ "operation_mode": "boost" }),
            "`eco`, `performance` for `operation_mode`",
        ),
        ("set_away_mode", json!({}), "needs a `away_mode`"),
        (
            "set_away_mode",
            json!({ "away_mode": "perhaps" }),
            "`true` or `false` for `away_mode`",
        ),
    ] {
        let said = tank.refuses(service, &data).await?;
        assert!(said.contains(why), "{service} {data}: {said}");
    }
    for (service, data, needs) in [
        ("turn_on", json!({}), ON_OFF),
        ("turn_off", json!({}), ON_OFF),
        (
            "set_temperature",
            json!({ "temperature": 50 }),
            TARGET_TEMPERATURE,
        ),
        (
            "set_operation_mode",
            json!({ "operation_mode": "eco" }),
            OPERATION_MODE,
        ),
        ("set_away_mode", json!({ "away_mode": true }), AWAY_MODE),
    ] {
        for looks in [json!({ "supported_features": 15 & !needs }), json!({})] {
            tank.says("eco", &looks)?;
            let said = tank.refuses(service, &data).await?;
            assert!(
                said.contains("the device cannot do that"),
                "{service}: {said}"
            );
        }
        tank.says(
            "eco",
            &json!({ "supported_features": needs, "operation_list": ["eco"] }),
        )?;
        tank.asks(service, &data).await?;
    }
    Ok(())
}

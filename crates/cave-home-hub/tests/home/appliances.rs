// SPDX-License-Identifier: Apache-2.0
//! The services of `humidifier`, `vacuum`, `lawn_mower` and `update`
//! (`components/{humidifier,vacuum,lawn_mower,update}/__init__.py` of Home
//! Assistant 2026.5.2).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::command::{Command, Humidifier, Install, LawnMower, Percent, Vacuum};
use cave_home_hub::feature::humidifier::MODES;
use cave_home_hub::feature::lawn_mower;
use cave_home_hub::feature::update::{BACKUP, INSTALL, SPECIFIC_VERSION};
use cave_home_hub::feature::vacuum::{
    CLEAN_SPOT, FAN_SPEED, LOCATE, PAUSE, RETURN_HOME, START, STOP,
};
use serde_json::{Value, json};

#[tokio::test]
async fn a_humidifier_is_switched_and_set() -> TestResult {
    let mut air = OneDevice::new("humidifier")?;
    air.says("on", &json!({ "min_humidity": 35, "max_humidity": 70 }))?;
    let half = Percent::new(50).ok_or("half is a part")?;
    for (service, data, expected) in [
        ("turn_on", json!({}), Humidifier::On),
        ("turn_off", json!({}), Humidifier::Off),
        ("toggle", json!({}), Humidifier::Off),
        (
            "set_humidity",
            json!({ "humidity": 50 }),
            Humidifier::Humidity(half),
        ),
    ] {
        let command = air.asks(service, &data).await?;
        assert_eq!(command, Command::Humidifier(expected), "{service} {data}");
    }
    for (data, why) in [
        (json!({ "humidity": 34 }), "35 to 70 for `humidity`"),
        (json!({ "humidity": 71 }), "35 to 70 for `humidity`"),
        (json!({ "humidity": 101 }), "0 to 100 for `humidity`"),
        (json!({}), "needs a `humidity`"),
    ] {
        let said = air.refuses("set_humidity", &data).await?;
        assert!(said.contains(why), "{data}: {said}");
    }
    let sleep = json!({ "mode": "sleep" });
    let said = air.refuses("set_mode", &sleep).await?;
    assert!(said.contains("the device cannot do that"), "{said}");
    // Without limits every part of a hundred is one, and the device has to know
    // what it does with a mode.
    air.says("off", &json!({ "supported_features": MODES }))?;
    for humidity in [0, 100] {
        air.asks("set_humidity", &json!({ "humidity": humidity }))
            .await?;
    }
    let command = air.asks("set_mode", &sleep).await?;
    let expected = Humidifier::Mode("sleep".to_owned());
    assert_eq!(command, Command::Humidifier(expected));
    let command = air.asks("toggle", &json!({})).await?;
    assert_eq!(command, Command::Humidifier(Humidifier::On));
    Ok(())
}

#[tokio::test]
async fn a_robot_is_sent_off_and_called_back() -> TestResult {
    let mut robot = OneDevice::new("vacuum")?;
    let quiet = json!({ "fan_speed": "quiet" });
    let nothing = json!({});
    for (service, data, needs, expected) in [
        ("start", &nothing, START, Vacuum::Start),
        ("pause", &nothing, PAUSE, Vacuum::Pause),
        ("stop", &nothing, STOP, Vacuum::Stop),
        (
            "return_to_base",
            &nothing,
            RETURN_HOME,
            Vacuum::ReturnToBase,
        ),
        ("clean_spot", &nothing, CLEAN_SPOT, Vacuum::CleanSpot),
        ("locate", &nothing, LOCATE, Vacuum::Locate),
        (
            "set_fan_speed",
            &quiet,
            FAN_SPEED,
            Vacuum::FanSpeed("quiet".to_owned()),
        ),
    ] {
        robot.says("docked", &json!({ "supported_features": needs }))?;
        let command = robot.asks(service, data).await?;
        assert_eq!(command, Command::Vacuum(expected), "{service}");
        for looks in [json!({ "supported_features": 0x7fff & !needs }), json!({})] {
            robot.says("docked", &looks)?;
            let said = robot.refuses(service, data).await?;
            assert!(
                said.contains("the device cannot do that"),
                "{service}: {said}"
            );
        }
    }
    robot.says("docked", &json!({ "supported_features": FAN_SPEED }))?;
    let said = robot.refuses("set_fan_speed", &nothing).await?;
    assert!(said.contains("needs a `fan_speed`"), "{said}");
    Ok(())
}

#[tokio::test]
async fn a_mower_is_sent_off_and_called_back() -> TestResult {
    let mut mower = OneDevice::new("lawn_mower")?;
    let nothing = json!({});
    for (service, needs, expected) in [
        ("start_mowing", lawn_mower::START_MOWING, LawnMower::Start),
        ("pause", lawn_mower::PAUSE, LawnMower::Pause),
        ("dock", lawn_mower::DOCK, LawnMower::Dock),
        ("stop", lawn_mower::STOP, LawnMower::Stop),
    ] {
        mower.says("docked", &json!({ "supported_features": needs }))?;
        let command = mower.asks(service, &nothing).await?;
        assert_eq!(command, Command::LawnMower(expected), "{service}");
        for looks in [json!({ "supported_features": 15 & !needs }), json!({})] {
            mower.says("docked", &looks)?;
            let said = mower.refuses(service, &nothing).await?;
            assert!(
                said.contains("the device cannot do that"),
                "{service}: {said}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_device_installs_the_software_there_is_for_it() -> TestResult {
    let mut plug = OneDevice::new("update")?;
    let looks = |can: u32, installed: &str, latest: Value| {
        json!({
            "supported_features": can, "installed_version": installed,
            "latest_version": latest, "in_progress": false,
        })
    };
    let install = |version: Option<&str>, backup| {
        let version = version.map(str::to_owned);
        Command::Install(Install { version, backup })
    };
    let all = INSTALL | SPECIFIC_VERSION | BACKUP;
    let (newest, older) = (json!({}), json!({ "version": "1.0" }));
    let safe = json!({ "backup": true });
    for (can, data, expected) in [
        (INSTALL, &newest, install(None, false)),
        (all, &older, install(Some("1.0"), false)),
        (all, &safe, install(None, true)),
    ] {
        plug.says("on", &looks(can, "1.1", json!("1.2")))?;
        assert_eq!(plug.asks("install", data).await?, expected, "{data}");
    }
    // Another version is one also if the latest one is there.
    plug.says("off", &looks(all, "1.2", json!("1.2")))?;
    assert_eq!(
        plug.asks("install", &older).await?,
        install(Some("1.0"), false)
    );
    let mut busy = looks(all, "1.1", json!("1.2"));
    busy["in_progress"] = json!(true);
    for (looks, data, why) in [
        (
            looks(all, "1.2", json!("1.2")),
            &newest,
            "there is no new version for the device",
        ),
        (
            looks(all, "1.2", json!(null)),
            &newest,
            "there is no new version for the device",
        ),
        (
            looks(INSTALL, "1.1", json!("1.2")),
            &older,
            "the device only takes the latest version",
        ),
        (
            looks(INSTALL, "1.1", json!("1.2")),
            &safe,
            "the device cannot save what is on it first",
        ),
        (busy, &newest, "the device is installing a version already"),
        (
            looks(BACKUP, "1.1", json!("1.2")),
            &newest,
            "the device cannot do that",
        ),
    ] {
        plug.says("on", &looks)?;
        let said = plug.refuses("install", data).await?;
        assert!(said.contains(why), "{looks} {data}: {said}");
    }
    Ok(())
}

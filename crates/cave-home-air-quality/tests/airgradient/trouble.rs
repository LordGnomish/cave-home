// SPDX-License-Identifier: Apache-2.0
//! A monitor that is away, says something else, or says less than before.

use crate::support::{Desk, NEWER, OLDER, home, indoors, reply, start};
use cave_home_air_quality::airgradient::{MonitorConfig, SILENT_AFTER};
use cave_home_energy::Lang;
use cave_home_energy::testing::{Log, Reply, TestResult};
use serde_json::{Value, json};

const CO2: &str = "sensor.airgradient_one_carbon_dioxide";
const AIR: &str = "sensor.airgradient_one_air";

#[tokio::test]
async fn one_that_is_away_is_not_available_and_comes_back() -> TestResult {
    let log = Log::listen();
    let mut desk = Desk::new(OLDER, &indoors(600)).await?;
    let home = home()?;
    let monitor = start(desk.config()?, &home)?;
    home.until_they_are(&[(CO2, "600"), (AIR, "good")]).await?;
    desk.device.unplug().await;
    home.until_they_are(&[(CO2, "unavailable"), (AIR, "unavailable")])
        .await?;
    let told = log.lines();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("does not answer — check that it has power"));
    desk.says(reply(&indoors(1500)));
    desk.device.plug_in_again().await?;
    home.until_they_are(&[(CO2, "1500"), (AIR, "poor")]).await?;
    // Each time is told of.
    desk.device.unplug().await;
    home.until_it_is(CO2, "unavailable").await?;
    assert_eq!(log.lines().len(), 2);
    monitor.stop().await;
    assert_eq!(home.state(CO2).as_deref(), Some("unavailable"));
    home.stop().await
}

/// Such as one that starts again. Whoever hears of bad air is not to hear of it twice.
#[tokio::test]
async fn one_that_is_away_for_a_moment_is_still_there() -> TestResult {
    let log = Log::listen();
    let desk = Desk::new(OLDER, &indoors(600)).await?;
    let home = home()?;
    let config = MonitorConfig {
        silent_after: SILENT_AFTER,
        ..desk.config()?
    };
    let monitor = start(config, &home)?;
    home.until_it_is(CO2, "600").await?;
    desk.says(Reply::With(500, String::new()));
    let asked = desk.device.asked().len();
    let question = format!("GET {OLDER}");
    desk.device.is_asked(&question, asked + 6).await?;
    assert_eq!(home.state(CO2).as_deref(), Some("600"));
    assert_eq!(log.lines(), [""; 0]);
    desk.says(reply(&indoors(700)));
    home.until_it_is(CO2, "700").await?;
    monitor.stop().await;
    home.stop().await
}

/// There is no air without any: a sensor that says 0 has not measured yet.
#[tokio::test]
async fn nothing_at_all_is_no_good_air() -> TestResult {
    let desk = Desk::new(OLDER, &indoors(600)).await?;
    let home = home()?;
    let monitor = start(desk.config()?, &home)?;
    home.until_it_is(AIR, "good").await?;
    desk.says(reply(&indoors(0)));
    home.until_they_are(&[(CO2, "0"), (AIR, "unknown")]).await?;
    monitor.stop().await;
    home.stop().await
}

/// It is not asked for the older form each time.
#[tokio::test]
async fn the_home_remembers_how_a_monitor_wants_to_be_asked() -> TestResult {
    let said = json!({
        "serialNumber": "02005e005301", "model": "P-1PSG", "firmware": "4.0.0", "boot": 1,
        "co2": 600,
    });
    let desk = Desk::new(NEWER, &said).await?;
    let home = home()?;
    let monitor = start(desk.config()?, &home)?;
    desk.device.is_asked(&format!("GET {NEWER}"), 4).await?;
    let asked = desk.device.asked();
    let older = asked.iter().filter(|asked| asked.what.contains(OLDER));
    assert_eq!(older.count(), 1);
    monitor.stop().await;
    home.stop().await
}

/// What a monitor does not say any more is unknown, and what cannot be as well.
#[tokio::test]
async fn what_nobody_knows_is_unknown() -> TestResult {
    let desk = Desk::new(OLDER, &indoors(600)).await?;
    let home = home()?;
    let monitor = start(desk.config()?, &home)?;
    home.until_it_is(CO2, "600").await?;
    let mut said = indoors(-1);
    said["pm02"] = json!("many");
    said["atmp"] = json!(-4.5);
    said.as_object_mut().ok_or("no object")?.remove("tvocIndex");
    desk.says(reply(&said));
    home.until_they_are(&[
        (CO2, "unknown"),
        (AIR, "unknown"),
        ("sensor.airgradient_one_pm2_5", "unknown"),
        ("sensor.airgradient_one_voc_index", "unknown"),
        ("sensor.airgradient_one_temperature", "-4.5"),
        ("sensor.airgradient_one_pm10", "3"),
    ])
    .await?;
    monitor.stop().await;
    home.stop().await
}

#[tokio::test]
async fn something_else_is_not_shown_and_told_once() -> TestResult {
    let log = Log::listen();
    let mut endless = indoors(600);
    endless["more"] = json!(" ".repeat(16 * 1024));
    for answer in [
        reply(&json!({ "rco2": 600 })),
        reply(&json!({ "serialno": "../x", "model": "I-9PSL", "firmware": "1", "boot": 1 })),
        reply(&json!([1, 2])),
        reply(&endless),
        reply(&Value::Null),
        Reply::With(500, String::new()),
    ] {
        let desk = Desk::new(OLDER, &Value::Null).await?;
        desk.says(answer);
        let home = home()?;
        let before = log.lines().len();
        // Nobody waits so long for one that has never answered.
        let config = MonitorConfig {
            silent_after: SILENT_AFTER,
            ..desk.config()?
        };
        let monitor = start(config, &home)?;
        desk.device.is_asked(&format!("GET {OLDER}"), 5).await?;
        assert!(home.home.own_entities("airgradient").is_empty());
        let lines = log.lines().split_off(before);
        let told = |line: &&String| line.contains("no AirGradient monitor that your home");
        assert_eq!(lines.iter().filter(told).count(), 1, "{lines:#?}");
        monitor.stop().await;
        home.stop().await?;
    }
    Ok(())
}

/// Another monitor has got the address: the first one is not there any more.
#[tokio::test]
async fn another_monitor_at_the_address_is_another_one() -> TestResult {
    let desk = Desk::new(OLDER, &indoors(600)).await?;
    let home = home()?;
    let monitor = start(desk.config()?, &home)?;
    home.until_it_is(CO2, "600").await?;
    let mut other = indoors(700);
    other["serialno"] = json!("02005e005302");
    desk.says(reply(&other));
    home.until_it_is(CO2, "unavailable").await?;
    home.until_it_is(&format!("{CO2}_2"), "700").await?;
    monitor.stop().await;
    home.stop().await
}

#[tokio::test]
async fn the_names_are_in_the_language_of_the_home() -> TestResult {
    for (language, name, advice) in [
        (
            Lang::En,
            "Bedroom Air",
            "Open a window to let in fresh air.",
        ),
        (
            Lang::De,
            "Bedroom Luft",
            "Ein Fenster öffnen, um frische Luft hereinzulassen.",
        ),
        (Lang::Tr, "Bedroom Hava", "Temiz hava için pencere açın."),
    ] {
        let desk = Desk::new(OLDER, &indoors(1500)).await?;
        let home = home()?;
        let config = MonitorConfig {
            name: Some("Bedroom".to_owned()),
            language,
            ..desk.config()?
        };
        let monitor = start(config, &home)?;
        let air = |home: &cave_home_energy::testing::TestHome| {
            let mut all = home.home.own_entities("airgradient").into_iter();
            all.find(|one| one.unique_id().ends_with("-air"))
        };
        home.until("the air", |home| air(home).is_some()).await?;
        let air = air(&home).ok_or("no air")?;
        assert_eq!(air.name().as_deref(), Some(name));
        let id = air.id().ok_or("gone")?;
        home.until_it_is(&id, "poor").await?;
        assert_eq!(home.attribute(&id, "advice"), advice);
        monitor.stop().await;
        home.stop().await?;
    }
    Ok(())
}

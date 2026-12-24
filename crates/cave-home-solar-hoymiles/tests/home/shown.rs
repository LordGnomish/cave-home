// SPDX-License-Identifier: Apache-2.0
//! What the home has of the inverters, by day and by night.

use crate::dtu::{Dtu, Manner, ask, config, home, inverter, silent};
use cave_home_energy::Lang;
use cave_home_energy::testing::{Log, TestHome, TestResult, within};
use cave_home_solar_hoymiles::home::{OpenDtu, OpenDtuConfig};
use serde_json::json;
use std::time::Duration;
use time::macros::datetime;

const fn hours(count: u64) -> Duration {
    Duration::from_secs(count * 3600)
}

const POWER: &str = "sensor.garage_ac_power";
const TODAY: &str = "sensor.garage_energy_today";
const TOTAL: &str = "sensor.garage_total_energy";

#[tokio::test]
async fn inverters_with_their_panels() -> TestResult {
    let garage = inverter("116180000001", "Garage", 600.0, (2500.0, 1234.5));
    let shed = inverter("116180000002", "", 100.0, (400.0, 80.0));
    for manner in [Manner::New, Manner::Old] {
        let dtu = Dtu::start(manner, vec![garage.clone(), shed.clone()]).await?;
        let home = home()?;
        let adapter = ask(&home, &dtu)?;
        home.until_they_are(&[
            (POWER, "600"),
            ("sensor.garage_ac_voltage", "231.5"),
            ("sensor.garage_ac_current", "2.61"),
            ("sensor.garage_frequency", "49.99"),
            ("sensor.garage_dc_power", "630"),
            (TODAY, "2.5"),
            (TOTAL, "1234.5"),
            ("sensor.garage_temperature", "38.5"),
            ("sensor.garage_efficiency", "95.238"),
            ("binary_sensor.garage_reachable", "on"),
            ("sensor.garage_panel_1_power", "450"),
            ("sensor.garage_panel_1_energy_today", "1.875"),
            ("sensor.garage_balcony_power", "150"),
            ("sensor.garage_balcony_voltage", "32.5"),
            ("sensor.garage_balcony_current", "4.25"),
            ("sensor.garage_balcony_total_energy", "308.625"),
            ("sensor.hoymiles_116180000002_ac_power", "100"),
        ])
        .await?;
        // Without the password there is no way to set it.
        assert_eq!(home.state("number.garage_power_limit"), None);
        let has = |id, name| home.attribute(id, name);
        assert_eq!(has(TODAY, "state_class"), json!("total_increasing"));
        assert_eq!(has(TODAY, "unit_of_measurement"), json!("kWh"));
        let class = has("binary_sensor.garage_reachable", "device_class");
        assert_eq!(class, json!("connectivity"));
        let entity = home.home.entities().get("sensor.garage_balcony_power");
        let unique_id = entity.map(|entity| entity.unique_id);
        assert_eq!(unique_id.as_deref(), Some("116180000001_panel_2_power"));
        let devices = home.home.devices().list();
        assert_eq!(devices.len(), 2);
        let mut serials: Vec<_> = devices
            .iter()
            .map(|device| device.serial_number.as_deref())
            .collect();
        serials.sort_unstable();
        assert_eq!(serials, [Some("116180000001"), Some("116180000002")]);
        assert_eq!(devices[0].manufacturer.as_deref(), Some("Hoymiles"));
        adapter.stop().await;
        // It has ended when that returns.
        assert_eq!(home.state(POWER).as_deref(), Some("unavailable"));
        home.stop().await?;
    }
    Ok(())
}

/// The evening, the night and the next morning, in which the yield of the day
/// begins again at 0. Then the inverter is gone at noon.
#[tokio::test]
async fn a_day_and_a_night() -> TestResult {
    let log = Log::listen();
    let garage = |power, yields| inverter("1", "Garage", power, yields);
    let dtu = Dtu::start(Manner::New, vec![garage(600.0, (2500.0, 1000.0))]).await?;
    let home = home()?;
    let adapter = ask(&home, &dtu)?;
    home.until_it_is(POWER, "600").await?;
    home.clock.pass(hours(9));
    dtu.has(vec![silent(garage(0.0, (4000.0, 1001.5)))]);
    home.until_it_is("binary_sensor.garage_reachable", "off")
        .await?;
    home.until_they_are(&[
        (POWER, "0"),
        ("sensor.garage_panel_1_power", "0"),
        ("sensor.garage_ac_voltage", "unknown"),
        (TODAY, "2.5"),
        (TOTAL, "1000"),
    ])
    .await?;
    home.clock.pass(hours(10));
    dtu.has(vec![garage(25.0, (0.0, 1001.5))]);
    home.until_they_are(&[(POWER, "25"), (TODAY, "0"), (TOTAL, "1001.5")])
        .await?;
    assert_eq!(log.lines(), [""; 0]);

    home.clock.pass(hours(5));
    dtu.has(vec![silent(garage(25.0, (800.0, 1002.0)))]);
    home.until_they_are(&[
        (POWER, "unavailable"),
        (TOTAL, "unavailable"),
        ("binary_sensor.garage_reachable", "off"),
    ])
    .await?;
    dtu.device.is_asked("GET /api/livedata/status", 10).await?;
    let said = "the inverter Garage does not answer to OpenDTU — check that it has sun and that \
                its cable is plugged in";
    assert_eq!(log.lines(), [said]);
    dtu.has(vec![garage(610.0, (900.0, 1002.1))]);
    home.until_it_is(POWER, "610").await?;
    dtu.device.is_asked("GET /api/livedata/status", 20).await?;
    let back = "the inverter Garage answers to OpenDTU now";
    assert_eq!(log.lines(), [said, back]);
    adapter.stop().await;
    home.stop().await
}

/// Nobody has said where the house is. An inverter that makes nothing any more
/// has said good night, and any other one is missed.
#[tokio::test]
async fn what_counts_as_good_night() -> TestResult {
    for (power, is_producing, after) in [
        (0.0, true, "0"),
        (3.0, false, "0"),
        (3.0, true, "unavailable"),
    ] {
        let mut garage = inverter("1", "Garage", power, (2500.0, 1000.0));
        garage["producing"] = json!(is_producing);
        let dtu = Dtu::start(Manner::New, vec![garage.clone()]).await?;
        let home = home()?;
        let config = OpenDtuConfig {
            site: None,
            ..config(&dtu)?
        };
        let adapter = OpenDtu::start(config, &home.home)?;
        home.until_it_is("sensor.garage_ac_voltage", "231.5")
            .await?;
        dtu.has(vec![silent(garage)]);
        home.until("the voltage is gone", |home| {
            home.state("sensor.garage_ac_voltage").as_deref() != Some("231.5")
        })
        .await?;
        home.until_it_is(POWER, after).await?;
        adapter.stop().await;
        home.stop().await?;
    }
    Ok(())
}

/// The hub starts at night. `OpenDTU` remembers what was made.
#[tokio::test]
async fn at_night_the_yields_are_those_that_opendtu_remembers() -> TestResult {
    let dtu = Dtu::start(
        Manner::New,
        vec![silent(inverter("1", "Garage", 0.0, (4000.0, 1001.5)))],
    )
    .await?;
    let home = TestHome::at(datetime!(2021-06-21 23:30 +2), "Europe/Berlin")?;
    let adapter = ask(&home, &dtu)?;
    home.until_they_are(&[(POWER, "0"), (TODAY, "4"), (TOTAL, "1001.5")])
        .await?;
    adapter.stop().await;
    home.stop().await
}

/// `OpenDTU` has just started, and has not heard of the inverter yet. Nobody
/// takes that for a counter that begins again.
#[tokio::test]
async fn numbers_that_are_all_zero_are_no_yields() -> TestResult {
    let garage = |power, yields| inverter("1", "Garage", power, yields);
    let dtu = Dtu::start(Manner::New, vec![garage(600.0, (2500.0, 1000.0))]).await?;
    let home = home()?;
    let adapter = ask(&home, &dtu)?;
    home.until_it_is(TOTAL, "1000").await?;
    let mut new = garage(0.0, (0.0, 0.0));
    new["limit_relative"] = json!(0);
    new["limit_absolute"] = json!(-1);
    dtu.has(vec![new]);
    home.until_they_are(&[(TOTAL, "unknown"), (TODAY, "unknown")])
        .await?;
    adapter.stop().await;
    home.stop().await
}

/// One that is taken out of the settings of `OpenDTU`, in German.
#[tokio::test]
async fn an_inverter_that_is_gone_from_the_list() -> TestResult {
    let garage = inverter("1", "Garage", 600.0, (2500.0, 1000.0));
    let shed = inverter("2", "Schuppen", 100.0, (400.0, 80.0));
    let dtu = Dtu::start(Manner::New, vec![garage.clone(), shed]).await?;
    let home = home()?;
    let config = OpenDtuConfig {
        language: Lang::De,
        ..config(&dtu)?
    };
    let adapter = OpenDtu::start(config, &home.home)?;
    home.until_they_are(&[
        ("sensor.garage_leistung", "600"),
        ("sensor.garage_modul_1_energie_heute", "1.875"),
        ("sensor.schuppen_leistung", "100"),
    ])
    .await?;
    dtu.has(vec![garage]);
    home.until_it_is("sensor.schuppen_leistung", "unavailable")
        .await?;
    home.until_it_is("binary_sensor.schuppen_erreichbar", "unavailable")
        .await?;
    assert_eq!(home.state("sensor.garage_leistung").as_deref(), Some("600"));
    within("the stop", adapter.stop()).await?;
    home.stop().await
}

/// It gave a little when it went in the evening, and gets up some time after
/// the sun.
#[tokio::test]
async fn an_inverter_sleeps_until_it_gets_up() -> TestResult {
    let log = Log::listen();
    let garage = |power| {
        let mut garage = inverter("1", "Garage", power, (4000.0, 1001.5));
        // This one does not say what comes from the panels.
        garage["INV"]["0"]["Power DC"] = json!(null);
        garage
    };
    let dtu = Dtu::start(Manner::New, vec![garage(3.0)]).await?;
    let home = home()?;
    let adapter = ask(&home, &dtu)?;
    home.until_it_is(POWER, "3").await?;
    // Half past ten in the evening, and twenty past five in the morning.
    home.clock.pass(hours(9) + hours(1) / 2);
    dtu.has(vec![silent(garage(0.0))]);
    home.until_it_is(POWER, "0").await?;
    home.clock.pass(hours(41) / 6);
    dtu.device.is_asked("GET /api/livedata/status", 10).await?;
    assert_eq!(home.state(POWER).as_deref(), Some("0"));
    assert_eq!(home.state("sensor.garage_dc_power"), None);
    assert_eq!(log.lines(), [""; 0]);
    adapter.stop().await;
    home.stop().await
}

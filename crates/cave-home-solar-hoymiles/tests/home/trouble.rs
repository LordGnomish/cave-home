// SPDX-License-Identifier: Apache-2.0
//! An `OpenDTU` that does not answer as it should.

use crate::dtu::{Dtu, Manner, ask, config, home, inverter};
use cave_home_energy::testing::{Log, Reply, TestResult, impatient, within};
use cave_home_solar_hoymiles::home::{OpenDtu, OpenDtuConfig};
use serde_json::json;
use std::time::Duration;

const POWER: &str = "sensor.garage_ac_power";

async fn lines(log: &Log, count: usize) -> TestResult {
    within("a line in the log", async {
        while log.lines().len() < count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

#[tokio::test]
async fn what_makes_no_sense_is_not_taken() -> TestResult {
    let garage = inverter("1", "Garage", 600.0, (2500.0, 1000.0));
    let dtu = Dtu::start(Manner::New, vec![garage.clone()]).await?;
    let home = home()?;
    let config = OpenDtuConfig {
        pace: impatient(),
        ..config(&dtu)?
    };
    let adapter = OpenDtu::start(config, &home.home)?;
    let whole = json!({ "inverters": [garage] }).to_string();
    for says in [
        Reply::With(200, "{}".to_owned()),
        Reply::With(200, whole[..whole.len() / 2].to_owned()),
        Reply::With(200, format!("{whole}{}", " ".repeat(300 * 1024))),
        Reply::With(500, whole.clone()),
        Reply::Bytes(vec![b'x'; 40_000]),
        Reply::Bytes(Vec::new()),
        Reply::Silence,
    ] {
        home.until_it_is(POWER, "600").await?;
        dtu.says(Some(says));
        home.until_it_is(POWER, "unavailable").await?;
        dtu.says(None);
    }
    home.until_it_is(POWER, "600").await?;
    adapter.stop().await;
    home.stop().await
}

/// One answer that is none is not worth a word.
#[tokio::test]
async fn an_opendtu_may_miss_one_question() -> TestResult {
    let log = Log::listen();
    let garage = |power| inverter("1", "Garage", power, (2500.0, 1000.0));
    let dtu = Dtu::start(Manner::New, vec![garage(600.0)]).await?;
    dtu.has_an_error();
    let home = home()?;
    let adapter = ask(&home, &dtu)?;
    home.until_it_is(POWER, "600").await?;
    for power in [500.0, 400.0, 300.0, 200.0] {
        dtu.has_an_error();
        dtu.has(vec![garage(power)]);
        home.until_it_is(POWER, &power.to_string()).await?;
    }
    assert_eq!(log.lines(), [""; 0]);
    adapter.stop().await;
    home.stop().await
}

/// Numbers that are none, names that are too long, and serial numbers that are
/// parts of an address.
#[tokio::test]
async fn odd_inverters_do_no_harm() -> TestResult {
    let mut odd = inverter("1", &"Long ".repeat(50), 600.0, (2500.0, 1000.0));
    odd["AC"]["0"]["Voltage"]["v"] = json!("much");
    odd["AC"]["0"]["Current"] = json!(null);
    odd["DC"] = json!([1, 2]);
    let path = inverter("1&x=/../", "Path", 1.0, (1.0, 1.0));
    let mut nobody = inverter("3", "Nobody", 1.0, (1.0, 1.0));
    nobody["serial"] = json!(3);
    let dtu = Dtu::start(Manner::New, vec![odd, path, nobody]).await?;
    let home = home()?;
    let adapter = ask(&home, &dtu)?;
    home.until("the inverter", |home| home.shown().len() > 5)
        .await?;
    dtu.device
        .is_asked("GET /api/livedata/status?inv=1", 3)
        .await?;
    let shown = home.shown();
    let is_long = |(id, _): &(String, String)| id.contains(".long_long_");
    assert!(shown.iter().all(is_long), "{shown:?}");
    let asked = dtu.device.asked();
    assert!(!asked.iter().any(|asked| asked.what.contains("x=")));
    let devices = home.home.devices().list();
    let name = devices.first().and_then(|device| device.name.clone());
    assert_eq!(name.map(|name| name.chars().count()), Some(64));
    adapter.stop().await;
    home.stop().await
}

#[tokio::test]
async fn the_log_says_what_to_do_once() -> TestResult {
    let log = Log::listen();
    let garage = inverter("1", "Garage", 600.0, (2500.0, 1000.0));
    let mut dtu = Dtu::start(Manner::Locked, vec![garage]).await?;
    let home = home()?;
    let adapter = ask(&home, &dtu)?;
    lines(&log, 1).await?;
    assert!(log.lines()[0].contains("wants its password"));
    dtu.is(Manner::New);
    home.until_it_is(POWER, "600").await?;
    let back = format!("OpenDTU at {} answers now", dtu.device.address);
    lines(&log, 2).await?;
    assert_eq!(log.lines()[1], back);
    dtu.device.unplug().await;
    lines(&log, 3).await?;
    home.until_it_is(POWER, "unavailable").await?;
    assert!(log.lines()[2].contains("does not answer — check that it has power"));
    dtu.device.plug_in_again().await?;
    home.until_it_is(POWER, "600").await?;
    lines(&log, 4).await?;
    assert_eq!(log.lines()[3], back);
    dtu.says(Some(Reply::With(404, String::new())));
    lines(&log, 5).await?;
    assert!(log.lines()[4].contains("is no OpenDTU"));
    let asked = dtu.device.asked().len();
    within("more questions", async {
        while dtu.device.asked().len() < asked + 5 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert_eq!(log.lines().len(), 5);
    adapter.stop().await;
    home.stop().await
}

#[tokio::test]
async fn the_end_comes_in_any_order() -> TestResult {
    let garage = inverter("1", "Garage", 600.0, (2500.0, 1000.0));
    let dtu = Dtu::start(Manner::New, vec![garage]).await?;
    let home = home()?;
    dtu.says(Some(Reply::Silence));
    let adapter = ask(&home, &dtu)?;
    dtu.device.is_asked("GET /api/livedata/status", 1).await?;
    within("the stop in the middle of a question", adapter.stop()).await?;
    dtu.says(None);
    let adapter = ask(&home, &dtu)?;
    home.until_it_is(POWER, "600").await?;
    home.home.stop().await?;
    within("the stop after the home", adapter.stop()).await?;
    Ok(())
}

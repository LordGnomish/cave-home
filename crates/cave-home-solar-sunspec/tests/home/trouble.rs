// SPDX-License-Identifier: Apache-2.0
//! Devices that do not answer as they should.

use crate::device::{Device, Mood};
use crate::roof::{BASE, Chain, RUNNING, at_pace, home, inverter, look_after, place, roof};
use cave_home_energy::testing::{Log, TestResult, impatient, within};
use cave_home_solar_sunspec::home::{SunSpec, SunSpecConfig};
use std::time::Duration;

const POWER: &str = "sensor.roof_8_ac_power";

async fn line_in(log: &Log, part: &str) -> TestResult {
    within(&format!("`{part}` in the log"), async {
        while !log.lines().iter().any(|line| line.contains(part)) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

/// Each of these ends, and the device is back when it is well again.
#[tokio::test]
async fn a_device_that_answers_badly_is_gone_until_it_answers_well() -> TestResult {
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let places = vec![place(&device, &[1])?];
    let adapter = at_pace(&home, places, impatient())?;
    for mood in [
        Mood::HangsUp,
        Mood::Refuses(4),
        Mood::Refuses(6),
        Mood::Says(vec![0; 600]),
        Mood::Says(vec![0, 0, 0, 5, 1, 3, 2, 0, 0]),
        Mood::Silent,
    ] {
        home.until_it_is(POWER, "5000").await?;
        device.is(mood);
        home.until_it_is(POWER, "unavailable").await?;
        device.is(Mood::Well);
    }
    home.until_it_is(POWER, "5000").await?;
    assert_eq!(device.connections().0, 1, "never two at once");
    adapter.stop().await;
    home.stop().await
}

/// One question without an answer is not worth a word.
#[tokio::test]
async fn a_device_may_miss_one_question() -> TestResult {
    let log = Log::listen();
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    for power in 1..10 {
        device.hang_up();
        device.put(1, BASE, &roof(power, 10_000, RUNNING, [0, 1000, 1000]));
        home.until_it_is(POWER, &power.to_string()).await?;
    }
    assert_eq!(log.lines(), [""; 0]);
    adapter.stop().await;
    home.stop().await
}

#[tokio::test]
async fn a_device_that_is_no_inverter_is_told_in_the_log_once() -> TestResult {
    let log = Log::listen();
    let [other, meterless] = [Device::plug_in().await?, Device::plug_in().await?];
    other.put(1, BASE, &[1, 2, 3]);
    // It says who it is, and nothing the home understands.
    let chain = Chain::new().who("Sunmaker", "Box", "B-1").end();
    meterless.put(1, BASE, &chain);
    let home = home()?;
    let places = vec![place(&other, &[1])?, place(&meterless, &[1])?];
    let adapter = look_after(&home, places)?;
    for device in [&other, &meterless] {
        line_in(&log, &format!("the inverter at {}", device.address)).await?;
        device.is_asked(20).await?;
    }
    let lines = log.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("switch on `SunSpec` in its settings"));
    assert_eq!(home.shown(), []);
    // Somebody switches it on.
    other.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    home.until_it_is(POWER, "5000").await?;
    adapter.stop().await;
    home.stop().await
}

/// A chain that goes round and round, and one that goes beyond the last
/// register.
#[tokio::test]
async fn a_chain_without_an_end_is_read_to_a_certain_point() -> TestResult {
    let [short, long] = [Device::plug_in().await?, Device::plug_in().await?];
    let mut endless = Chain::new()
        .who("Sunmaker", "Endless", "E-1")
        .model(103, &inverter(10, 1000, RUNNING))
        .end();
    endless.truncate(endless.len() - 2);
    for _ in 0..200 {
        endless.extend([64_000, 0]);
    }
    short.put(1, BASE, &endless);
    let mut beyond = Chain::new()
        .who("Sunmaker", "Beyond", "B-1")
        .model(103, &inverter(20, 1000, RUNNING))
        .end();
    beyond.truncate(beyond.len() - 2);
    beyond.extend([64_000, 60_000]);
    long.put(1, BASE, &beyond);
    let home = home()?;
    let places = vec![place(&short, &[1])?, place(&long, &[1])?];
    let adapter = look_after(&home, places)?;
    home.until_they_are(&[
        ("sensor.endless_ac_power", "10"),
        ("sensor.beyond_ac_power", "20"),
    ])
    .await?;
    adapter.stop().await;
    home.stop().await
}

/// Two addresses, two units that are the same one, and two devices that have
/// the same number.
#[tokio::test]
async fn a_device_that_is_named_twice_is_shown_once() -> TestResult {
    let log = Log::listen();
    let device = Device::plug_in().await?;
    let twins = Chain::new()
        .who("Sunmaker", "Twin", "T-1")
        .model(103, &inverter(10, 1000, RUNNING))
        .who("Sunmaker", "Twin", "T-1")
        .model(103, &inverter(20, 1000, RUNNING))
        .who("Sunmaker", "Nameless", "0000")
        .model(103, &inverter(30, 1000, RUNNING))
        .end();
    device.put(1, BASE, &twins);
    device.put(2, BASE, &twins);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1, 2])?])?;
    home.until_they_are(&[
        ("sensor.twin_ac_power", "10"),
        ("sensor.twin_ac_power_2", "20"),
        ("sensor.nameless_ac_power", "30"),
        // Nothing tells this one from the other.
        ("sensor.nameless_ac_power_2", "30"),
    ])
    .await?;
    line_in(&log, "is named twice").await?;
    device.is_asked(60).await?;
    assert_eq!(log.lines().len(), 1);
    assert_eq!(home.state("sensor.twin_ac_power_3"), None);
    adapter.stop().await;
    home.stop().await
}

/// The household gets a new inverter, which has the address of the old one.
#[tokio::test]
async fn another_inverter_in_the_same_place_is_another_one() -> TestResult {
    let mut device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    device.unplug().await;
    device.clear(1);
    let chain = Chain::new()
        .who("Sunmaker", "Roof 10", "R-2000")
        .model(103, &inverter(700, 1, RUNNING))
        .end();
    device.put(1, BASE, &chain);
    device.plug_in_again().await?;
    home.until_they_are(&[("sensor.roof_10_ac_power", "700"), (POWER, "unavailable")])
        .await?;
    adapter.stop().await;
    home.stop().await
}

/// Nothing hangs when somebody stops first, whoever that is.
#[tokio::test]
async fn the_end_comes_in_any_order() -> TestResult {
    let device = Device::plug_in().await?;
    device.is(Mood::Silent);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    device.is_asked(1).await?;
    within("the stop in the middle of a question", adapter.stop()).await?;
    device.is(Mood::Well);
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    home.home.stop().await?;
    within("the stop after the home", adapter.stop()).await?;
    let nowhere = std::thread::spawn({
        let home = home.home.clone();
        move || SunSpec::start(SunSpecConfig::default(), &home).is_err()
    });
    assert_eq!(nowhere.join().ok(), Some(true));
    Ok(())
}

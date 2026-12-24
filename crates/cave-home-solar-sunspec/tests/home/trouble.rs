// SPDX-License-Identifier: Apache-2.0
//! Devices that do not answer as they should.

use crate::device::{Device, Mood};
use crate::roof::{BASE, Chain, RUNNING, at_pace, home, inverter, look_after, place, roof};
use cave_home_energy::testing::{Log, TestResult, impatient, quick, within};
use cave_home_energy::{Address, Pace};
use cave_home_hub::Event;
use cave_home_solar_sunspec::home::{SunSpec, SunSpecConfig};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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

/// Where the values of the inverter and of its meter begin in [`roof`].
const OF_INVERTER: u16 = BASE + 2 + 68 + 2;
const OF_METER: u16 = OF_INVERTER + 50 + 68 + 2;

/// A device that says that it cannot answers. What is behind it is asked all
/// the same.
#[tokio::test]
async fn an_inverter_that_refuses_does_not_take_its_meter_along() -> TestResult {
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    device.is(Mood::RefusesAt(OF_INVERTER, 4));
    home.until_it_is(POWER, "unavailable").await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [77, 1000, 1000]));
    home.until_it_is("sensor.meter_power", "77").await?;
    adapter.stop().await;
    home.stop().await
}

/// Each question without an answer takes its time, so nobody else behind the
/// same address is asked then.
#[tokio::test]
async fn nobody_else_is_asked_where_nobody_answers() -> TestResult {
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = at_pace(&home, vec![place(&device, &[1])?], impatient())?;
    home.until_it_is("sensor.meter_power", "0").await?;
    device.is(Mood::SilentAt(OF_INVERTER));
    home.until_it_is("sensor.meter_power", "unavailable")
        .await?;
    let asked: Vec<u16> = device.asked().iter().map(|asked| asked.2).collect();
    let last = asked.iter().rposition(|at| *at == OF_METER);
    let silent = asked.iter().rposition(|at| *at == OF_INVERTER);
    assert!(last < silent);
    let after = last.map_or(0, |last| last + 1);
    let silent = asked[after..].iter().filter(|at| **at == OF_INVERTER);
    assert!(silent.count() >= 2);
    adapter.stop().await;
    home.stop().await
}

/// It gets a new program, tells more than before, and calls itself something
/// else.
#[tokio::test]
async fn an_inverter_with_a_new_program_is_the_same_one() -> TestResult {
    let mut device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_they_are(&[(POWER, "5000"), ("sensor.meter_power", "0")])
        .await?;
    device.unplug().await;
    device.clear(1);
    let chain = Chain::new()
        .who("Sunmaker", "Roof 8 plus", "R-1000")
        .model(120, &[0; 26])
        .model(103, &inverter(700, 11_000, RUNNING))
        .end();
    device.put(1, BASE, &chain);
    device.plug_in_again().await?;
    home.until_it_is(POWER, "700").await?;
    let name = home.attribute(POWER, "friendly_name");
    assert_eq!(name, "Roof 8 plus AC power");
    home.until_it_is("sensor.meter_power", "unavailable")
        .await?;
    adapter.stop().await;
    home.stop().await
}

/// What is wrong with an address changes, and the log says each of it when it
/// begins.
#[tokio::test]
async fn the_log_says_what_is_wrong_now() -> TestResult {
    let log = Log::listen();
    let [well, odd] = [Device::plug_in().await?, Device::plug_in().await?];
    let whole = roof(5000, 10_000, RUNNING, [0, 1000, 1000]);
    well.put(1, BASE, &whole);
    let home = home()?;
    let first = look_after(&home, vec![place(&well, &[1])?, place(&odd, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    line_in(&log, "switch on `SunSpec`").await?;
    odd.put(1, BASE, &whole);
    line_in(&log, "is named twice").await?;
    let count = log.lines().len();
    odd.clear(1);
    within("another line in the log", async {
        while log.lines().len() == count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert!(log.lines()[count].contains("switch on `SunSpec`"));
    assert_eq!(count, 2, "{:?}", log.lines());
    first.stop().await;
    home.until_it_is(POWER, "unavailable").await?;
    home.stop().await
}

/// One question without an answer is not worth a word.
#[tokio::test]
async fn a_device_may_miss_one_question() -> TestResult {
    let log = Log::listen();
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    // Neither before anything is known of it nor afterwards.
    device.is(Mood::HangsUpOnce);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is("sensor.meter_power", "0").await?;
    for power in 1..10 {
        device.hang_up();
        device.is(Mood::HangsUpOnce);
        device.put(1, BASE, &roof(power, 10_000, RUNNING, [power, 1000, 1000]));
        // The inverter is asked first, and then its meter.
        let power = power.to_string();
        home.until_it_is(POWER, &power).await?;
        home.until_it_is("sensor.meter_power", &power).await?;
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
    assert!(lines[0].contains("`units`"), "{lines:?}");
    assert_eq!(home.shown(), []);
    // Somebody switches it on.
    other.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    home.until_it_is(POWER, "5000").await?;
    adapter.stop().await;
    home.stop().await
}

/// Some have nothing behind their last model, and some have zeros.
#[tokio::test]
async fn a_chain_can_end_without_saying_so() -> TestResult {
    let [short, zeros] = [Device::plug_in().await?, Device::plug_in().await?];
    let chain = |name| {
        let chain = Chain::new()
            .who("Sunmaker", name, name)
            .model(103, &inverter(10, 1000, RUNNING));
        let mut chain = chain.end();
        chain.truncate(chain.len() - 2);
        chain
    };
    short.put(1, BASE, &chain("Short"));
    let mut long = chain("Zeros");
    long.resize(long.len() + 500, 0);
    zeros.put(1, BASE, &long);
    let home = home()?;
    let places = vec![place(&short, &[1])?, place(&zeros, &[1])?];
    let adapter = look_after(&home, places)?;
    home.until_it_is("sensor.short_ac_power", "10").await?;
    home.until_it_is("sensor.zeros_ac_power", "10").await?;
    let heads = zeros.asked().into_iter();
    let beyond = heads.filter(|asked| asked.2 > BASE + 130).count();
    assert!(beyond <= 1, "{beyond}");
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
    let entity = home.home.entities().get("sensor.twin_ac_power_2");
    let unique_id = entity.map(|entity| entity.unique_id);
    assert_eq!(unique_id.as_deref(), Some("Sunmaker_T-1#2_power"));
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

/// The strings are there in the list, and cannot be read.
#[tokio::test]
async fn a_model_that_is_refused_is_left_out() -> TestResult {
    let log = Log::listen();
    let mut strings = vec![0; 28];
    strings[6] = 1;
    strings[19] = 900;
    let chain = Chain::new()
        .who("Sunmaker", "Roof 8", "R-1000")
        .model(103, &inverter(5000, 10_000, RUNNING))
        .model(160, &strings)
        .end();
    let device = Device::plug_in().await?;
    device.put(1, BASE, &chain);
    let of_strings = OF_INVERTER + 50 + 2;
    device.is(Mood::RefusesAt(of_strings, 2));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    let string = "sensor.roof_8_string_1_power";
    assert_eq!(home.state(string), None);
    device.is(Mood::Well);
    home.until_it_is(string, "900").await?;
    // Once is not worth a word.
    let gone = Arc::new(AtomicUsize::new(0));
    let count = gone.clone();
    let listening = home.home.bus().async_listen_dyn(
        "state_changed",
        Arc::new(move |event: &Event| {
            if event.data["entity_id"] == string {
                count.fetch_add(1, Ordering::SeqCst);
            }
        }),
    );
    device.is(Mood::RefusesOnceAt(of_strings, 6));
    device.is_asked(10).await?;
    assert_eq!(gone.load(Ordering::SeqCst), 0);
    drop(listening);
    device.is(Mood::RefusesAt(of_strings, 2));
    home.until_it_is(string, "unavailable").await?;
    device.put(1, OF_INVERTER, &inverter(4000, 10_000, RUNNING));
    home.until_it_is(POWER, "4000").await?;
    assert_eq!(log.lines(), [""; 0]);
    adapter.stop().await;
    home.stop().await
}

/// Nothing is left of a device whose only model is refused.
#[tokio::test]
async fn a_meter_that_refuses_is_not_available() -> TestResult {
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is("sensor.meter_power", "0").await?;
    device.is(Mood::RefusesAt(OF_METER, 4));
    home.until_it_is("sensor.meter_power", "unavailable")
        .await?;
    assert_eq!(home.state(POWER).as_deref(), Some("5000"));
    adapter.stop().await;
    home.stop().await
}

/// After a power cut the inverter is back before the meter behind it.
#[tokio::test]
async fn a_meter_that_comes_later_is_found() -> TestResult {
    let mut device = Device::plug_in().await?;
    let whole = roof(5000, 10_000, RUNNING, [0, 1000, 1000]);
    device.put(1, BASE, &whole);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is("sensor.meter_power", "0").await?;
    device.unplug().await;
    device.clear(1);
    let alone = Chain::new()
        .who("Sunmaker", "Roof 8", "R-1000")
        .model(103, &inverter(700, 11_000, RUNNING))
        .end();
    device.put(1, BASE, &alone);
    device.plug_in_again().await?;
    home.until_they_are(&[(POWER, "700"), ("sensor.meter_power", "unavailable")])
        .await?;
    // It looks for it now and then, and not all the time.
    let heads = || {
        device
            .asked()
            .iter()
            .filter(|asked| asked.2 == BASE)
            .count()
    };
    let before = heads();
    device.is_asked(20).await?;
    assert_eq!(heads(), before);
    home.clock.pass(Duration::from_secs(2 * 60));
    device.is_asked(20).await?;
    assert_eq!(heads(), before);
    home.clock.pass(Duration::from_secs(4 * 60));
    device.is_asked(20).await?;
    assert_eq!(heads(), before + 1);
    device.put(1, BASE, &whole);
    home.clock.pass(Duration::from_secs(6 * 60));
    home.until_it_is("sensor.meter_power", "0").await?;
    let found = heads();
    home.clock.pass(Duration::from_secs(6 * 60));
    device.is_asked(20).await?;
    assert_eq!(heads(), found);
    adapter.stop().await;
    home.stop().await
}

/// Once by its name and once by its number, and asked at two paces.
#[tokio::test]
async fn a_device_at_two_paces_is_shown_once() -> TestResult {
    let log = Log::listen();
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let mut by_name = place(&device, &[1])?;
    let port = device.address.port();
    by_name.address = Address::read("localhost", port)?;
    by_name.pace = Pace {
        poll: Duration::from_millis(30),
        ..quick()
    };
    let adapter = look_after(&home, vec![place(&device, &[1])?, by_name])?;
    home.until_it_is(POWER, "5000").await?;
    line_in(&log, "is named twice").await?;
    assert_eq!(log.lines().len(), 1);
    assert_eq!(home.state("sensor.roof_8_ac_power_2"), None);
    adapter.stop().await;
    home.stop().await
}

/// One inverter with two connections: the second one takes over when the first
/// one fails, and keeps it.
#[tokio::test]
async fn a_device_stays_with_the_connection_that_shows_it() -> TestResult {
    let log = Log::listen();
    let [mut first, mut second] = [Device::plug_in().await?, Device::plug_in().await?];
    first.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    second.put(1, BASE, &roof(700, 10_000, RUNNING, [0, 1000, 1000]));
    second.unplug().await;
    let home = home()?;
    let adapter = look_after(&home, vec![place(&first, &[1])?, place(&second, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    second.plug_in_again().await?;
    line_in(&log, "is named twice").await?;
    first.unplug().await;
    home.until_they_are(&[(POWER, "700"), ("sensor.meter_power", "0")])
        .await?;
    let of_first = || {
        let asked = first.asked().into_iter();
        asked.filter(|asked| asked.2 == OF_INVERTER).count()
    };
    let before = of_first();
    // It is missed again and again meanwhile.
    tokio::time::sleep(Duration::from_millis(300)).await;
    first.plug_in_again().await?;
    first.is_asked(60).await?;
    let of_first = first.asked().into_iter();
    let after = of_first.filter(|asked| asked.2 == OF_INVERTER).count();
    assert_eq!(after, before);
    second.put(1, OF_INVERTER, &inverter(800, 10_000, RUNNING));
    home.until_it_is(POWER, "800").await?;
    assert_eq!(home.state("sensor.meter_power").as_deref(), Some("0"));
    adapter.stop().await;
    home.stop().await
}

/// The first of two connections is gone since noon. It says nothing about the
/// inverter that the second one shows, neither at night nor in the morning.
#[tokio::test]
async fn who_does_not_show_a_device_does_not_send_it_to_sleep() -> TestResult {
    let [mut first, second] = [Device::plug_in().await?, Device::plug_in().await?];
    first.put(1, BASE, &roof(5000, 9_990_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&first, &[1])?, place(&second, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;
    second.put(1, BASE, &roof(700, 10_000_000, RUNNING, [0, 1000, 1000]));
    first.unplug().await;
    let shown = [
        (POWER, "700"),
        ("sensor.roof_8_total_energy", "10000"),
        ("sensor.roof_8_status", "running"),
        ("sensor.roof_8_ac_voltage", "230.1"),
        ("binary_sensor.roof_8_problem", "off"),
        ("sensor.meter_power", "0"),
    ];
    home.until_they_are(&shown).await?;
    // Half past ten in the evening, and half past eight the next morning.
    for hours in [10 * 3600 + 1800, 10 * 3600] {
        home.clock.pass(Duration::from_secs(hours));
        tokio::time::sleep(Duration::from_millis(300)).await;
        for (id, state) in shown {
            assert_eq!(home.state(id).as_deref(), Some(state), "{id}");
        }
    }
    adapter.stop().await;
    home.stop().await
}

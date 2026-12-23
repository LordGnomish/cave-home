// SPDX-License-Identifier: Apache-2.0
//! How much is written for a home with a hundred devices in a day.
//!
//! The day passes in a few seconds. `cargo test -p cave-home-mqtt --test storage
//! day -- --nocapture` prints the numbers that are in `HANDOFF.md`.

use super::{Home, SECOND, TestResult, at, hello, message, puback, published, state, subscribe};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{SaveTimes, Schedule};
use std::time::Duration;

const DAY: u32 = 86_400;

/// What a flash card is written in at least, in bytes.
const PAGE: usize = 4096;

/// What has been written.
#[derive(Clone, Copy, Debug, Default)]
struct Written {
    times: usize,
    bytes: usize,
    /// The pages these bytes lie on, with the one that is begun and was written
    /// before.
    pages: usize,
}

/// What a device reports, about as long as it is in a home.
fn report(second: u32, device: u32) -> String {
    let value = f64::from((second / 7 + device * 13) % 400) / 10.0;
    format!(
        "{{\"Time\":\"2024-03-09T{:02}:{:02}:{:02}\",\"Temperature\":{value:.1},\"Humidity\":{},\
         \"Battery\":87,\"Signal\":-{}}}",
        second / 3600,
        second / 60 % 60,
        second % 60,
        40 + device % 20,
        50 + (second / 60 + device) % 30
    )
}

/// The home is there for `seconds`:
///
/// * 1 meter that says something every second;
/// * 20 plugs, every ten seconds;
/// * 60 sensors, every minute;
/// * 9 lamps, each switched once an hour;
/// * 10 valves with a battery, which wake up every ten minutes, are sent what
///   has waited and sleep again. Each is told something once an hour.
///
/// All of it is retained but the commands. With `panel` there is a client on top
/// that wants everything at `QoS` 1 and has a session, and is away all the time.
fn live(seconds: u32, panel: bool) -> TestResult<Written> {
    let mut home = Home::new()?;
    let mut schedule = Schedule::new(SaveTimes::DEFAULT);
    let mut written = Written::default();
    home.connect("hub", 0);
    if panel {
        home.connect("panel", u32::MAX);
        home.broker
            .handle("panel", subscribe("home/#", QoS::AtLeastOnce));
        home.broker.network_disconnect("panel");
    }
    for valve in 90..100 {
        let client_id = format!("valve-{valve}");
        home.connect(&client_id, u32::MAX);
        let filter = format!("command/{valve}");
        home.broker
            .handle(&client_id, subscribe(&filter, QoS::AtLeastOnce));
        home.broker.network_disconnect(&client_id);
    }
    for second in 0..seconds {
        home.wait(SECOND);
        for device in 0..100 {
            let every = match device {
                0 => 1,
                1..=20 => 10,
                21..=80 => 60,
                81..=89 => 3600,
                _ => 600,
            };
            if (second + device * 7) % every != 0 {
                continue;
            }
            let topic = format!("home/device-{device:02}/state");
            let say = at(QoS::AtLeastOnce, 1, state(&topic, &report(second, device)));
            if device < 90 {
                home.publish("hub", say);
                continue;
            }
            let client_id = format!("valve-{device}");
            let actions = home.broker.connect(hello(&client_id, u32::MAX));
            for command in published(&actions, &client_id) {
                let id = command.packet_id.ok_or("no packet identifier")?;
                home.broker.handle(&client_id, puback(id));
            }
            home.publish(&client_id, say);
            home.broker.network_disconnect(&client_id);
        }
        if second % 360 == 0 {
            let command = message(&format!("command/{}", 90 + second / 360 % 10), "21.5");
            home.publish("hub", at(QoS::AtLeastOnce, 1, command));
        }

        let now = home.clock.now;
        if let Some(pressing) = home.broker.take_pressing() {
            schedule.changed(pressing, now);
        }
        if schedule.due().is_some_and(|due| due <= now) {
            schedule.begins(now);
            let before = home.disk.contents().bytes;
            if home.save()? {
                let bytes = home.disk.contents().bytes - before;
                written.times += 1;
                written.bytes += bytes;
                written.pages += bytes.div_ceil(PAGE) + 1;
            }
            schedule.ended(false, now);
        }
    }
    Ok(written)
}

#[test]
fn a_day_of_a_home_with_a_hundred_devices() -> TestResult {
    let written = live(DAY, false)?;
    println!(
        "a day: {written:?}, {} bytes on pages",
        written.pages * PAGE
    );
    // The commands for the valves come ten times an hour, and all the others
    // every five minutes.
    assert!((288..800).contains(&written.times), "{written:?}");
    assert!(written.bytes < 20_000_000, "{written:?}");
    Ok(())
}

/// Every message is one more that waits, and none may be lost for longer than a
/// minute.
#[test]
fn an_hour_with_a_client_that_is_away_and_wants_everything() -> TestResult {
    let written = live(DAY / 24, true)?;
    println!(
        "an hour: {written:?}, {} bytes on pages",
        written.pages * PAGE
    );
    assert!(written.times <= 61, "{written:?}");
    Ok(())
}

/// A meter that says something every second, and no more.
#[test]
fn a_sensor_that_speaks_every_second_is_not_written_every_second() -> TestResult {
    let mut home = Home::new()?;
    let mut schedule = Schedule::new(SaveTimes::DEFAULT);
    let mut times = 0;
    home.connect("meter", 0);
    for second in 0..3600_u32 {
        home.wait(SECOND);
        home.publish("meter", state("meter", &second.to_string()));
        let now = home.clock.now;
        if let Some(pressing) = home.broker.take_pressing() {
            schedule.changed(pressing, now);
        }
        // Whatever is not on disk is no older than five minutes.
        let due = schedule.due().ok_or("something has changed")?;
        assert!(due - now <= Duration::from_secs(300));
        if due <= now {
            schedule.begins(now);
            times += usize::from(home.save()?);
        }
    }
    // The first message, and then every five minutes.
    assert_eq!(times, 12);
    Ok(())
}

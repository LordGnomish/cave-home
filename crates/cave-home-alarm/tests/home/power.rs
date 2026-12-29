// SPDX-License-Identifier: Apache-2.0
//! The power fails in a bad moment: while the disk is full, after somebody has set
//! the clock, or while the home stops.

use crate::support::{HOUSE, House, ID, Scratch, TestError, TestResult, pause, read};
use cave_home_alarm::home::{Alarms, FILE_NAME};
use cave_home_hub::{Event, Home, HomeConfig, TestClock};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use time::macros::datetime;
use tokio::time::Instant;

/// While there is a folder of this name nothing can be written.
fn in_the_way(scratch: &Scratch) -> PathBuf {
    scratch.path().join(format!(".{FILE_NAME}.unfinished"))
}

/// The power fails: whatever the stop writes is not there afterwards.
async fn without_power(house: House) -> Result<(TestClock, Scratch), TestError> {
    let there = fs::read(house.scratch.file()).ok();
    let House {
        home,
        alarms,
        hands,
        scratch,
        ..
    } = house;
    let _ = alarms.stop().await;
    home.stop().await?;
    let _ = fs::remove_dir_all(in_the_way(&scratch));
    match there {
        Some(there) => fs::write(scratch.file(), there)?,
        None => drop(fs::remove_file(scratch.file())),
    }
    Ok((hands, scratch))
}

#[tokio::test(start_paused = true)]
async fn what_could_not_be_saved_is_unknown_after_a_power_failure() -> TestResult {
    for is_armed_before in [false, true] {
        let house = House::new(HOUSE)?;
        if is_armed_before {
            house.ask("arm_away", Some("2580")).await?;
        }
        house.after(50).await;
        fs::create_dir(in_the_way(&house.scratch))?;
        let order = if is_armed_before {
            "disarm"
        } else {
            "arm_away"
        };
        house.ask(order, Some("2580")).await?;
        house.after(50).await;
        let (hands, scratch) = without_power(house).await?;
        let house = House::with(HOUSE, hands, scratch)?;
        assert_eq!(house.state(), "unknown", "{order}");
        house.stop().await?;
    }
    // Once there is room again, it is known again.
    let house = House::new(HOUSE)?;
    house.after(1).await;
    fs::create_dir(in_the_way(&house.scratch))?;
    house.ask("arm_away", Some("2580")).await?;
    house.after(50).await;
    fs::remove_dir(in_the_way(&house.scratch))?;
    house.after(61).await;
    let (hands, scratch) = without_power(house).await?;
    let house = House::with(HOUSE, hands, scratch)?;
    assert_eq!(house.state(), "armed_away");
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn an_alarm_goes_on_after_somebody_has_set_the_clock() -> TestResult {
    for to in [
        datetime!(2026-12-24 13:00 UTC),
        datetime!(2019-01-01 0:00 UTC),
    ] {
        let house = House::new(HOUSE)?;
        house.ask("arm_away", Some("2580")).await?;
        house.after(41).await;
        house.ask("trigger", None).await?;
        assert_eq!(house.after(21).await, "triggered");
        house.hands.set(to);
        house.after(61).await;
        let (hands, scratch) = without_power(house).await?;
        let house = House::with(HOUSE, hands, scratch)?;
        assert_eq!(house.state(), "triggered", "{to}");
        house.stop().await?;
    }
    Ok(())
}

/// Whoever is told that it is armed finds it so.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn an_order_while_the_home_stops_is_kept_or_refused() -> TestResult {
    for step in 0..200 {
        let house = House::new(HOUSE)?;
        tokio::time::sleep(Duration::from_millis(5)).await;
        let House {
            home,
            alarms,
            hands,
            scratch,
            ..
        } = house;
        let is_told = Arc::new(AtomicBool::new(false));
        let tells = is_told.clone();
        let hear = move |event: &Event| {
            if event.data["new_state"]["state"] == "arming" {
                tells.store(true, Ordering::SeqCst);
            }
        };
        let _listening = home.bus().async_listen_dyn("state_changed", Arc::new(hear));
        let its = home.clone();
        let arm = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_micros(step * 10)).await;
            let data = Some(json!({ "entity_id": ID, "code": "2580" }));
            let services = its.services();
            let arm = services.call("alarm_control_panel", "alarm_arm_away", data, None, false);
            drop(arm.await);
        });
        alarms.stop().await?;
        arm.await?;
        home.stop().await?;
        let house = House::with(HOUSE, hands, scratch)?;
        let expected = if is_told.load(Ordering::SeqCst) {
            "arming"
        } else {
            "disarmed"
        };
        assert_eq!(house.state(), expected, "{step}");
        house.stop().await?;
    }
    Ok(())
}

/// The pauses go on after a restart.
#[tokio::test(start_paused = true)]
async fn a_restart_gives_nobody_more_codes_to_try() -> TestResult {
    let mut house = House::new(HOUSE)?;
    let begun = Instant::now();
    for _ in 0..4 {
        for _ in 0..5 {
            house.refuses("disarm", Some("0000")).await?;
        }
        house = house.restart(HOUSE, Duration::from_secs(1)).await?;
    }
    assert!(begun.elapsed().as_secs() > 60, "{:?}", begun.elapsed());
    // The right one ends them, also for the next start.
    house.ask("disarm", Some("2580")).await?;
    let house = house.restart(HOUSE, Duration::from_secs(1)).await?;
    let begun = Instant::now();
    house.refuses("disarm", Some("0000")).await?;
    assert_eq!(begun.elapsed().as_secs(), 0);
    house.stop().await
}

/// The rules are there only when the alarm of the start is over, and something else
/// has been noticed.
#[tokio::test(start_paused = true)]
async fn rules_that_come_late_do_not_silence_a_new_alarm() -> TestResult {
    let text = HOUSE.replace("trigger_time: 100", "trigger_time: 5");
    let house = House::new(&text)?;
    house.ask("arm_away", Some("2580")).await?;
    house.after(41).await;
    house.ask("trigger", None).await?;
    assert_eq!(house.after(21).await, "triggered");
    let (hands, scratch) = house.leave().await?;
    let data_dir = scratch.path().to_owned();
    let home = Home::prepare(HomeConfig { data_dir })?;
    let home = home.with_clock(hands.clock()).start();
    let config = read(&text).map_err(|problems| problems.join("\n"))?;
    let alarms = Alarms::start(config, &home)?;
    let is = |state| home.states().is_state(ID, state);
    pause(Duration::from_secs(36)).await;
    assert!(is("armed_away"));
    let data = Some(json!({ "entity_id": ID }));
    let services = home.services();
    let trigger = services.call("alarm_control_panel", "alarm_trigger", data, None, false);
    trigger.await?;
    alarms.rules_are_there();
    assert!(is("pending"));
    pause(Duration::from_secs(20)).await;
    assert!(is("triggered"));
    alarms.stop().await?;
    home.stop().await?;
    Ok(())
}

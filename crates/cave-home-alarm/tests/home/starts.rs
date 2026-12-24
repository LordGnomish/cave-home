// SPDX-License-Identifier: Apache-2.0
//! What an alarm is after a start. It never says what is not so.

use crate::support::{HOUSE, House, TestError, TestResult};
use cave_home_alarm::home::{Alarms, AlarmsError, Config};
use serde_json::json;
use std::fs;
use std::time::Duration;
use time::macros::datetime;

const fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

/// A house in which somebody has just armed the alarm.
async fn leaving() -> Result<House, TestError> {
    let house = House::new(HOUSE)?;
    house.ask("arm_away", Some("2580")).await?;
    Ok(house)
}

/// A house in which it is armed.
async fn armed() -> Result<House, TestError> {
    let house = leaving().await?;
    assert_eq!(house.after(40).await, "armed_away");
    Ok(house)
}

#[tokio::test(start_paused = true)]
async fn somebody_who_leaves_finds_it_armed() -> TestResult {
    let house = leaving().await?;
    house.after(10).await;
    let house = house.restart(HOUSE, seconds(10)).await?;
    assert_eq!(house.state(), "arming");
    assert_eq!(house.attribute("previous_state"), json!("disarmed"));
    assert_eq!(house.after(19).await, "arming");
    assert_eq!(house.after(1).await, "armed_away");
    // One that was armed a moment ago is armed.
    let house = house.restart(HOUSE, seconds(1)).await?;
    assert_eq!(house.state(), "armed_away");
    house.stop().await?;

    let house = leaving().await?;
    let house = house.restart(HOUSE, seconds(3600)).await?;
    assert_eq!(house.state(), "armed_away");
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn somebody_who_comes_has_the_rest_of_the_time() -> TestResult {
    let house = armed().await?;
    house.ask("trigger", None).await?;
    house.after(5).await;
    let house = house.restart(HOUSE, seconds(5)).await?;
    assert_eq!(house.state(), "pending");
    assert_eq!(house.after(9).await, "pending");
    assert_eq!(house.after(1).await, "triggered");
    let house = house.restart(HOUSE, seconds(30)).await?;
    assert_eq!(house.state(), "triggered");
    assert_eq!(house.after(69).await, "triggered");
    assert_eq!(house.after(1).await, "armed_away");
    house.stop().await
}

/// Nobody has heard it, however long the home was without power.
#[tokio::test(start_paused = true)]
async fn an_alarm_that_was_about_to_sound_sounds_after_the_start() -> TestResult {
    let house = armed().await?;
    house.ask("trigger", None).await?;
    let house = house.restart(HOUSE, seconds(7200)).await?;
    assert_eq!(house.state(), "triggered");
    assert_eq!(house.after(99).await, "triggered");
    assert_eq!(house.after(1).await, "armed_away");
    // One that has sounded does not begin again.
    house.ask("trigger", None).await?;
    assert_eq!(house.after(20).await, "triggered");
    let house = house.restart(HOUSE, seconds(7200)).await?;
    assert_eq!(house.state(), "armed_away");
    house.stop().await
}

/// A small computer without a battery wakes up in the past. Nobody knows how long
/// it was off.
#[tokio::test(start_paused = true)]
async fn a_clock_that_shows_the_past_after_the_start_shortens_no_time() -> TestResult {
    let house = armed().await?;
    house.ask("trigger", None).await?;
    house.after(1).await;
    let at_the_power_failure = fs::read(house.scratch.file())?;
    house.after(14).await;
    let (hands, scratch) = house.leave().await?;
    fs::write(scratch.file(), at_the_power_failure)?;
    hands.set(datetime!(1970-01-01 00:01 UTC));
    let house = House::with(HOUSE, hands, scratch)?;
    assert_eq!(house.after(19).await, "pending");
    // Now it asks somebody for the time.
    house.hands.set(datetime!(2026-12-24 10:30 UTC));
    assert_eq!(house.after(1).await, "triggered");
    house.hands.set(datetime!(2026-12-20 10:30 UTC));
    assert_eq!(house.after(99).await, "triggered");
    // Whoever stops the home has written down what was left.
    let (hands, scratch) = house.leave().await?;
    hands.set(datetime!(1970-01-01 00:01 UTC));
    let house = House::with(HOUSE, hands, scratch)?;
    assert_eq!(house.state(), "triggered");
    assert_eq!(house.after(1).await, "armed_away");
    house.stop().await
}

/// The power fails, and nobody stops the home.
#[tokio::test(start_paused = true)]
async fn what_has_changed_is_on_the_disk_at_once() -> TestResult {
    let house = armed().await?;
    let content = fs::read_to_string(house.scratch.file())?;
    assert!(content.contains("\"armed_away\""), "{content}");
    house.ask("trigger", None).await?;
    house.after(1).await;
    let content = fs::read_to_string(house.scratch.file())?;
    assert!(content.contains("\"pending\""), "{content}");
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn nobody_says_it_is_disarmed_if_nobody_knows() -> TestResult {
    let damage: [fn(&std::path::Path) -> std::io::Result<()>; 4] = [
        |file| fs::write(file, "{"),
        |file| fs::write(file, "{\"version\": 1, \"alarms\": {}}"),
        |file| {
            let content = fs::read_to_string(file)?;
            fs::write(file, content.replace("armed_away", "armed"))
        },
        |file| fs::remove_file(file),
    ];
    for damage in damage {
        let (hands, scratch) = armed().await?.leave().await?;
        damage(&scratch.file())?;
        let house = House::with(HOUSE, hands, scratch)?;
        assert_eq!(house.state(), "unknown");
        // It is still so after the next start, and it sounds all the same.
        let house = house.restart(HOUSE, seconds(5)).await?;
        assert_eq!(house.state(), "unknown");
        house.ask("trigger", None).await?;
        assert_eq!(house.after(20).await, "triggered");
        house.ask("disarm", Some("2580")).await?;
        let house = house.restart(HOUSE, seconds(5)).await?;
        assert_eq!(house.state(), "disarmed");
        house.stop().await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_file_of_a_newer_version_stays_as_it_is() -> TestResult {
    let house = armed().await?;
    let (hands, scratch) = house.leave().await?;
    let newer = "{\"version\": 2}";
    fs::write(scratch.file(), newer)?;
    let started = House::with(HOUSE, hands, scratch);
    let error = started.err().ok_or("it has started")?;
    assert!(
        matches!(error.downcast_ref(), Some(AlarmsError::Newer { .. })),
        "{error}"
    );
    Ok(())
}

/// Somebody has made a mistake in the section: the alarm is not there, and is as
/// it was when that is corrected. One that is taken out is gone.
#[tokio::test(start_paused = true)]
async fn an_alarm_that_nobody_can_read_is_not_forgotten() -> TestResult {
    let (hands, scratch) = armed().await?.leave().await?;
    let house = House::of(Config::not_read(), hands, scratch)?;
    assert_eq!(house.state(), "unavailable");
    let house = house.restart(HOUSE, seconds(5)).await?;
    assert_eq!(house.state(), "armed_away");
    let house = house.restart("", seconds(5)).await?;
    assert_eq!(house.state(), "nothing");
    let house = house.restart(HOUSE, seconds(5)).await?;
    assert_eq!(house.state(), "disarmed");
    house.stop().await
}

/// Another code or another time does not disarm the house.
#[tokio::test(start_paused = true)]
async fn an_alarm_with_other_settings_is_as_it_was() -> TestResult {
    let house = armed().await?;
    let text = HOUSE.replace("2580", "1379");
    let house = house.restart(&text, seconds(5)).await?;
    assert_eq!(house.state(), "armed_away");
    assert!(house.ask("disarm", Some("2580")).await.is_err());
    house.ask("disarm", Some("1379")).await?;
    house.stop().await
}

/// A home that has stopped has no alarm that does something by itself.
#[tokio::test(start_paused = true)]
async fn it_ends_with_the_home() -> TestResult {
    let house = leaving().await?;
    house.home.stop().await?;
    let before = house.state();
    assert_eq!(house.after(60).await, before);
    assert!(house.alarms.stop().await.is_err());
    Ok(())
}

#[test]
fn without_a_runtime_there_is_no_alarm() -> TestResult {
    let scratch = crate::support::Scratch::new()?;
    let data_dir = scratch.path().to_owned();
    let runtime = tokio::runtime::Runtime::new()?;
    let home = {
        let _entered = runtime.enter();
        cave_home_hub::Home::start(cave_home_hub::HomeConfig { data_dir })?
    };
    let started = Alarms::start(Config::default(), &home);
    assert!(matches!(started, Err(AlarmsError::NoRuntime)));
    Ok(())
}

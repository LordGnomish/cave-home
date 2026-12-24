// SPDX-License-Identifier: Apache-2.0
//! A box that is away, starts anew, is slow, or says something odd.

use crate::devices::{AWNING, awning, motor, wind};
use crate::support::{House, Scratch, TestResult, config, home_in, quick, until, within};
use crate::tahoma::{Obeys, Tahoma};
use cave_home_cover::somfy::{Somfy, SomfyStatus};
use serde_json::{Value, json};
use std::time::Duration;

const ID: &str = "cover.terrace_awning";

#[tokio::test]
async fn a_box_that_comes_back_is_found_again() -> TestResult {
    let mut house = House::with(vec![awning()]).await?;
    house.tahoma.goes_away().await;
    house.until_it_is(SomfyStatus::Away).await?;
    house.until_state(ID, "unavailable").await?;
    // Somebody has moved it by hand in the meantime.
    house.tahoma.says(AWNING, "core:OpenClosedState", "closed");
    house.tahoma.comes_back().await?;
    house.until_state(ID, "closed").await?;
    assert_eq!(house.somfy.status(), SomfyStatus::Connected);
    house.stop().await
}

/// A box that has just started has not found everything yet. Somebody looks
/// again after a minute, and not only after an hour.
#[tokio::test]
async fn a_box_that_comes_back_is_looked_at_twice() -> TestResult {
    let mut house = House::set_up(vec![awning(), wind()], |config| {
        config.pace.settle = Duration::from_millis(300);
    })
    .await?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    house.tahoma.has(vec![wind()]);
    house.tahoma.comes_back().await?;
    house.until_it_is(SomfyStatus::Connected).await?;
    assert_eq!(house.state(ID), "unavailable");
    house.tahoma.has(vec![awning(), wind()]);
    house.until_state(ID, "open").await?;
    // The same when nobody has missed it.
    house.tahoma.has(vec![wind()]);
    house.tahoma.forgets_listeners();
    house.until_state(ID, "unavailable").await?;
    house.tahoma.has(vec![awning(), wind()]);
    house.until_state(ID, "open").await?;
    // That is enough for the next hour.
    let looks = house.tahoma.asked("setup");
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(house.tahoma.asked("setup") <= looks + 1);
    house.stop().await
}

/// As long as it does not say what a motor can do, somebody looks every minute.
#[tokio::test]
async fn a_box_is_looked_at_until_it_says_what_a_motor_can_do() -> TestResult {
    let url = "rts://1234-1234-1234/1";
    let mut house = House::set_up(vec![motor(url, "Terrace awning")], |config| {
        config.pace.settle = Duration::from_millis(50);
    })
    .await?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    let bare = json!({ "deviceURL": url, "label": "RTS 1", "definition": {} });
    house.tahoma.has(vec![bare]);
    house.tahoma.comes_back().await?;
    let looks = house.tahoma.asked("setup");
    house
        .until("it was looked at again and again", || {
            house.tahoma.asked("setup") > looks + 4
        })
        .await?;
    assert_eq!(house.state(ID), "unknown");
    assert_eq!(house.attribute(ID, "supported_features"), json!(11));
    house.stop().await
}

/// The box starts anew so quickly that nobody misses it. Whatever has happened
/// meanwhile is not in the news.
#[tokio::test]
async fn a_box_that_forgets_who_listens_is_told_again() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    let before = house.tahoma.asked("events/register");
    house.tahoma.forgets_listeners();
    house.tahoma.says(AWNING, "core:OpenClosedState", "closed");
    house.until_state(ID, "closed").await?;
    assert!(house.tahoma.asked("events/register") > before);
    // Nobody has begun again from the very beginning.
    assert_eq!(house.tahoma.asked("apiVersion"), 1);
    // It did not become unavailable for that, and the news go on.
    house.tahoma.says(AWNING, "core:OpenClosedState", "open");
    house.until_state(ID, "open").await?;
    assert_eq!(house.somfy.status(), SomfyStatus::Connected);
    house.stop().await
}

#[tokio::test]
async fn a_home_that_starts_first_waits_for_its_box() -> TestResult {
    let mut tahoma = Tahoma::start(vec![awning()]).await?;
    tahoma.goes_away().await;
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let somfy = Somfy::start(&config(&tahoma, &folder, quick())?, &home)?;
    let house = House {
        tahoma,
        home,
        somfy,
        folder,
    };
    house.until_it_is(SomfyStatus::Away).await?;
    let mut house = house;
    house.tahoma.comes_back().await?;
    house.until_state(ID, "open").await?;
    house.stop().await
}

/// A box with too much to do is not away, and is left alone for a while.
#[tokio::test]
async fn too_many_questions_do_not_end_the_connection_at_once() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house.tahoma.behave(|manners| manners.busy_news = true);
    house.until_it_is(SomfyStatus::Away).await?;
    house.tahoma.behave(|manners| manners.busy_news = false);
    house.until_state(ID, "open").await?;
    house.stop().await
}

/// A part of the box has not come up yet. That is no word about who listens.
#[tokio::test]
async fn a_box_that_is_only_half_there_is_away() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace.first_pause = Duration::from_secs(3600);
        config.pace.longest_pause = Duration::from_secs(3600);
    })
    .await?;
    let says = Some(("events/listener", 502, "<html>".to_owned()));
    house.tahoma.behave(|manners| manners.says = says);
    house.until_it_is(SomfyStatus::Away).await?;
    assert_eq!(house.tahoma.asked("events/register"), 1);
    house.stop().await
}

#[tokio::test]
async fn an_answer_that_nobody_can_read_is_no_devices() -> TestResult {
    let long = "x".repeat(9 * 1024 * 1024);
    let long = format!("{{\"devices\": [], \"more\": \"{long}\"}}");
    for odd in [
        "",
        "[]",
        "{\"devices\": 3}",
        "<html>",
        "{\"devices\": [",
        &long,
    ] {
        let tahoma = Tahoma::start(vec![awning()]).await?;
        let says = Some(("setup", 200, odd.to_owned()));
        tahoma.behave(|manners| manners.says = says);
        let folder = Scratch::new()?;
        let home = home_in(&folder)?;
        let somfy = Somfy::start(&config(&tahoma, &folder, quick())?, &home)?;
        until(&home, "somebody says so", || {
            somfy.status() == SomfyStatus::NoBox
        })
        .await?;
        tahoma.behave(|manners| manners.says = None);
        until(&home, "the awning is there", || {
            somfy.status() == SomfyStatus::Connected
        })
        .await?;
        somfy.stop().await;
        within(home.stop()).await??;
    }
    Ok(())
}

/// One device that is described oddly does not take the others with it.
#[tokio::test]
async fn an_odd_device_is_left_out() -> TestResult {
    let odd = json!([null, 7, { "deviceURL": 7 }, { "deviceURL": "x" }]);
    let mut devices = odd.as_array().cloned().unwrap_or_default();
    devices.push(awning());
    let house = House::with(devices).await?;
    for odd in [
        "7",
        "{\"name\": 7}",
        "{\"name\": \"DeviceStateChangedEvent\"}",
    ] {
        house.tahoma.happens(&serde_json::from_str(odd)?);
    }
    house.tahoma.says(AWNING, "core:OpenClosedState", "closed");
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// A stop does not wait for a box that takes its time, and says good-bye to
/// one that does not.
#[tokio::test]
async fn a_stop_is_quick_and_says_good_bye() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    assert_eq!(house.tahoma.listeners(), 1);
    let House {
        tahoma,
        home,
        somfy,
        folder: _folder,
    } = house;
    within(somfy.stop()).await?;
    assert_eq!(tahoma.listeners(), 0);
    until(&home, "it is not available", || {
        crate::support::state(&home, ID) == "unavailable"
    })
    .await?;
    within(home.stop()).await??;

    let house = House::with(vec![awning()]).await?;
    house
        .tahoma
        .behave(|manners| manners.slow = Some(("events", Duration::from_secs(3600))));
    within(house.stop()).await?
}

/// The home stops while somebody waits for a motor.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_motor() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house
        .tahoma
        .behave(|manners| manners.obeys = Obeys::Nothing);
    let home = house.home.clone();
    let waits = tokio::spawn(async move {
        crate::support::call(&home, "cover.close_cover", ID, Value::Null).await
    });
    house
        .until("the order is there", || house.tahoma.orders().len() == 1)
        .await?;
    house.stop().await?;
    within(waits).await???;
    Ok(())
}

/// It stops when the order has gone out and the answer is still on its way.
#[tokio::test]
async fn a_stop_between_an_order_and_its_answer_leaves_nobody_waiting() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace.first_word = Duration::from_secs(3600);
    })
    .await?;
    house
        .tahoma
        .behave(|manners| manners.slow = Some(("exec/apply", Duration::from_millis(600))));
    let home = house.home.clone();
    let waits = tokio::spawn(async move {
        crate::support::call(&home, "cover.close_cover", ID, Value::Null).await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let House { somfy, home, .. } = house;
    within(somfy.stop()).await?;
    within(waits).await???;
    within(home.stop()).await??;
    Ok(())
}

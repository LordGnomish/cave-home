// SPDX-License-Identifier: Apache-2.0
//! What a device says becomes its state, and nothing else does.

use crate::device::{Device, lamp};
use crate::support::{Changes, Hub, Scratch, TestResult, broker};
use serde_json::json;

const LAMP: &str = "switch.reading_lamp";

#[tokio::test]
async fn a_press_at_the_wall_is_seen_at_once_and_a_report_that_says_the_same_is_no_news()
-> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let mut changes = Changes::of(&hub.home);
    for state in ["on", "off", "on"] {
        lamp.press(0)?;
        hub.until_it_is(LAMP, state).await?;
        lamp.reports()?;
    }
    lamp.press(0)?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(changes.so_far(LAMP), ["on", "off", "on", "off"]);
    assert_eq!(hub.attributes(LAMP), json!({}), "a switch has none");
    hub.stop().await
}

#[tokio::test]
async fn a_command_changes_nothing_until_the_device_says_what_it_has_done() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = Device {
        obeys: false,
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is(LAMP, "off").await?;
    let mut changes = Changes::of(&hub.home);
    hub.call("switch.turn_on", LAMP, json!({})).await?;
    lamp.command().await?;
    // The same as before. Then somebody presses the button.
    lamp.reports()?;
    lamp.press(0)?;
    hub.until_it_is(LAMP, "on").await?;
    lamp.press(0)?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(changes.so_far(LAMP), ["on", "off"]);
    hub.stop().await
}

#[tokio::test]
async fn a_device_with_words_of_its_own_is_understood() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = Device {
        words: ["AUS".to_owned(), "AN".to_owned()],
        outputs: vec![true],
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is(LAMP, "on").await?;
    lamp.press(0)?;
    hub.until_it_is(LAMP, "off").await?;

    // A word that is none of the two: nobody knows how it is now.
    lamp.says("stat/lamp/POWER", "HOLD")?;
    hub.until_it_is(LAMP, "unknown").await?;
    lamp.press(0)?;
    hub.until_it_is(LAMP, "on").await?;
    hub.stop().await
}

/// A household can have the broker keep states. What was kept can be older
/// than the last change, and it does not say how old it is.
#[tokio::test]
async fn a_state_that_was_kept_is_not_taken_for_the_state_of_now() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, broker()).await?;
    hub.says_for_later("stat/lamp/POWER", "ON").await?;
    hub.says_for_later("stat/lamp/RESULT", r#"{"POWER":"ON"}"#)
        .await?;
    let report = json!({ "Uptime": "0T00:05:00", "POWER": "ON" });
    hub.says_for_later("tele/lamp/STATE", &report.to_string())
        .await?;
    let mut ear = hub.listener("stat/lamp/POWER").await?;
    let _lamp = lamp().plug_in(&hub).await?;
    // It has said everything it says by itself. Only what was kept is left.
    assert_eq!(ear.next().await?.1, "ON");
    assert_eq!(ear.next().await?.1, "OFF");
    let mut changes = Changes::of(&hub.home);
    hub.listen().await?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(changes.so_far(LAMP), ["unknown", "off"]);
    hub.stop().await
}

/// Anybody at the broker can publish anything anywhere, and the documentation
/// shows how a household has its devices do that.
#[tokio::test]
async fn messages_that_are_not_from_a_device_make_nothing_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut ear = hub.listener("cmnd/#").await?;
    for (topic, payload) in [
        ("stat/garage/POWER", "ON"),
        ("stat/garage/RESULT", r#"{"POWER":"ON"}"#),
        ("tele/garage/SENSOR", r#"{"Temperature":4.5}"#),
        ("tele/garage/LWT", "Here I am"),
        ("tele/garage/LWT", "Offline"),
        ("tele/garage/LWT", ""),
        ("tele/garage/STATE", "[1,2,3]"),
        ("tele/garage/STATE", ""),
        ("tele/garage/door/LWT", "Online"),
        ("garage/tele/LWT", "Online"),
        ("tele/tasmotas/LWT", "Online"),
        ("cmnd/garage/POWER", "ON"),
        ("weather/today", "snow"),
    ] {
        hub.says(topic, payload).await?;
    }
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(hub.ids(), [LAMP]);
    assert_eq!(hub.home.devices().list().len(), 1);
    // None of them was asked anything: the first question is for the lamp.
    let other = ("cmnd/garage/POWER".to_owned(), "ON".to_owned());
    assert_eq!(ear.next().await?, other);
    let first = ("cmnd/lamp/Status".to_owned(), "5".to_owned());
    assert_eq!(ear.next().await?, first);
    hub.stop().await
}

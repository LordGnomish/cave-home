// SPDX-License-Identifier: Apache-2.0
//! Strips without power, strips that say something strange, and addresses that
//! are not what they were.

use crate::strip::{Says, Strip, kitchen, many, television};
use crate::support::{Changes, Hub, TestResult, impatient};
use cave_home_hub::{Attributes, NewEntity};
use serde_json::json;
use std::time::Duration;

const LIGHT: &str = "light.television";

#[tokio::test]
async fn ten_strips_lose_their_power_together_and_come_back() -> TestResult {
    let mut strips = many(10).await?;
    let hub = Hub::with(&strips.iter().collect::<Vec<_>>())?;
    let all_are = |state: &'static str| {
        move |hub: &Hub| {
            let lights = hub.lights();
            lights.len() == 10 && lights.iter().all(|(_, shown)| shown == state)
        }
    };
    hub.until("ten strips", all_are("on")).await?;
    for strip in &mut strips {
        strip.unplug().await;
    }
    hub.until("none of them", all_are("unavailable")).await?;
    // One without power is left out, as everywhere in the home.
    hub.call("light.turn_off", "light.strip_1", json!({}))
        .await?;
    hub.call("wled.effect", "light.strip_1", json!({ "speed": 1 }))
        .await?;
    for strip in &mut strips {
        strip.with(|model| model.state["on"] = json!(false));
        strip.plug_in_again().await?;
    }
    hub.until("all of them", all_are("off")).await?;
    hub.call("light.turn_on", "light.strip_7", json!({}))
        .await?;
    assert_eq!(hub.state("light.strip_7").as_deref(), Some("on"));
    assert_eq!(strips[0].commands().len(), 0);
    hub.stop().await
}

/// It has no power when the hub starts.
#[tokio::test]
async fn a_strip_that_comes_later_is_added_then() -> TestResult {
    let mut strip = Strip::plug_in(television()).await?;
    strip.unplug().await;
    let hub = Hub::with(&[&strip])?;
    let other = Strip::plug_in(television()).await?;
    assert_eq!(other.lines(), 0);
    assert_eq!(hub.shown(), []);
    strip.plug_in_again().await?;
    hub.until_it_is(LIGHT, "on").await?;
    hub.stop().await
}

/// Not a word comes back, and the connection stays.
#[tokio::test]
async fn a_strip_that_says_nothing_is_not_available() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is(LIGHT, "on").await?;
    for path in ["/json/si", "/ws", "line"] {
        strip.says(path, Says::Nothing);
    }
    strip.hang_up();
    hub.until_it_is(LIGHT, "unavailable").await?;
    strip.is_well();
    hub.until_it_is(LIGHT, "on").await?;
    hub.stop().await
}

/// The strip is there, and has no time for a moment or closes a connection. It
/// is asked again at once.
#[tokio::test]
async fn a_strip_that_is_busy_for_a_moment_stays_in_the_home() -> TestResult {
    let mut model = television();
    model.info["ws"] = json!(-1);
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    let mut changes = Changes::of(&hub.home);
    for says in [
        Says::Text(503, r#"{"error":3}"#.to_owned()),
        Says::Raw(Vec::new()),
    ] {
        let asked = strip.times("GET /json/si");
        strip.says_once("/json/si", says.clone());
        strip.says_once("/json/si", says);
        // The next one may be on its way already.
        strip.is_asked("GET /json/si", asked + 5).await?;
    }
    strip.with(|model| model.state["bri"] = json!(7));
    hub.until_it_has(LIGHT, "brightness", json!(7)).await?;
    assert_eq!(changes.so_far(LIGHT).len(), 1);
    hub.stop().await
}

/// Somebody has taken a part out of the home that they do not need there.
#[tokio::test]
async fn an_entity_that_is_removed_leaves_the_others_as_they_are() -> TestResult {
    let mut strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (sink, shelf) = ("light.kitchen_sink", "light.kitchen");
    hub.until_it_is(sink, "on").await?;
    hub.home.remove_entity(sink)?;
    strip.app(|model| {
        model.state["bri"] = json!(20);
        model.state["seg"][1]["bri"] = json!(30);
    });
    hub.until_it_has("light.kitchen_main", "brightness", json!(20))
        .await?;
    hub.call("light.turn_off", shelf, json!({})).await?;
    assert_eq!(hub.state(shelf).as_deref(), Some("off"));
    // What has its name now is something else.
    let other = hub.home.add(
        NewEntity {
            platform: "test".to_owned(),
            unique_id: "1".to_owned(),
            domain: "light".to_owned(),
            name: "Kitchen Sink".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some(sink));
    other.report("on", Attributes::new())?;
    let mut changes = Changes::of(&hub.home);
    strip.app(|model| model.state["seg"][1]["bri"] = json!(40));
    strip.unplug().await;
    hub.until_it_is(shelf, "unavailable").await?;
    strip.plug_in_again().await?;
    hub.until_it_is(shelf, "off").await?;
    assert_eq!(changes.so_far(sink).len(), 0);
    // Nobody has asked for it again.
    let known = hub.home.entities().list();
    let ours = known.iter().filter(|one| one.platform == "wled");
    assert!(ours.clone().count() > 0);
    assert!(!ours.clone().any(|one| one.unique_id == "00005e005302_1"));
    hub.stop().await
}

/// One answer that is lost is nothing yet.
#[tokio::test]
async fn a_strip_that_stumbles_once_stays_in_the_home() -> TestResult {
    let mut model = television();
    model.info["ws"] = json!(-1);
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    let mut changes = Changes::of(&hub.home);
    for _ in 0..5 {
        let asked = strip.times("GET /json/si");
        strip.says("/json/si", Says::Text(503, r#"{"error":3}"#.to_owned()));
        strip.is_asked("GET /json/si", asked + 1).await?;
        strip.is_well();
        // The one that is asked now may still have been refused.
        strip.is_asked("GET /json/si", asked + 4).await?;
        hub.until_it_is(LIGHT, "on").await?;
        let gone = changes.so_far(LIGHT);
        if gone.is_empty() {
            return hub.stop().await;
        }
    }
    Err("it was gone every time".into())
}

#[tokio::test]
async fn an_answer_that_is_none_is_no_strip() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    let report = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut report = strip.with(|model| json!({ "state": model.state, "info": model.info }));
        change(&mut report);
        Says::Text(200, report.to_string())
    };
    let large = |report: &mut serde_json::Value| report["x"] = json!("x".repeat(300_000));
    let good = strip.with(|model| json!({ "state": model.state, "info": model.info }).to_string());
    let long_head = format!(
        "HTTP/1.1 200 X\r\nX: {}\r\nContent-Length: {}\r\n\r\n{good}",
        "x".repeat(100_000),
        good.len()
    );
    let endless = {
        let mut bytes = b"HTTP/1.1 200 X\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..40 {
            bytes.extend(b"2710\r\n");
            bytes.extend([b' '; 10_000]);
            bytes.extend(b"\r\n");
        }
        bytes
    };
    for says in [
        Says::Text(200, String::new()),
        Says::Text(200, "<html>".to_owned()),
        Says::Text(200, "[".repeat(100_000)),
        Says::Text(404, "nothing".to_owned()),
        Says::Text(302, String::new()),
        Says::Text(500, good),
        report(&large),
        report(&|report| report["info"]["mac"] = json!("")),
        report(&|report| report["info"] = json!(null)),
        report(&|report| report["state"] = json!([])),
        Says::Raw(b"\0\0\0\0\r\n\r\n".to_vec()),
        Says::Raw(Vec::new()),
        Says::Raw(b"HTTP/1.1 200 X\r\nContent-Length: 90000\r\n\r\n{\"state\"".to_vec()),
        Says::Raw(long_head.into_bytes()),
        Says::Raw(endless),
    ] {
        strip.says("/json/si", says);
        strip.says("/ws", Says::Text(503, String::new()));
        strip.hang_up();
        hub.until_it_is(LIGHT, "unavailable").await?;
        strip.is_well();
        hub.until_it_is(LIGHT, "on").await?;
    }
    hub.stop().await
}

/// The router has given the address to another strip. What somebody has removed
/// of the first one is there of the second.
#[tokio::test]
async fn another_strip_at_the_address_is_another_one_in_the_home() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    hub.home.remove_entity("number.television_speed")?;
    strip.app(|model| *model = kitchen());
    hub.until_it_is("light.kitchen_main", "on").await?;
    hub.until_it_is("number.kitchen_speed", "100").await?;
    // Its file with the presets has the same date.
    hub.until_it_is("select.kitchen_preset", "unknown").await?;
    assert_eq!(hub.state(LIGHT).as_deref(), Some("unavailable"));
    assert_eq!(hub.attribute("light.kitchen", "effect"), json!("Solid"));
    assert_eq!(hub.home.devices().list().len(), 2);
    hub.call("light.turn_off", "light.kitchen", json!({}))
        .await?;
    strip.app(|model| *model = television());
    hub.until_it_is(LIGHT, "on").await?;
    hub.until_it_is("light.kitchen", "unavailable").await?;
    hub.stop().await
}

/// By its name and by its number, say. When one way is gone the other one is
/// used.
#[tokio::test]
async fn a_strip_with_two_addresses_is_in_the_home_once() -> TestResult {
    let mut one = Strip::plug_in(television()).await?;
    let mut other = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&one, &one, &other])?;
    hub.until_it_is(LIGHT, "on").await?;
    one.is_asked("GET /json/si", 1).await?;
    other.is_asked("GET /json/si", 2).await?;
    assert_eq!(hub.lights().len(), 1);
    let (first, second) = if other.times("GET /json/eff") == 0 {
        (&mut one, &mut other)
    } else {
        (&mut other, &mut one)
    };
    assert_eq!(second.times("GET /json/eff"), 0);
    second.with(|model| model.state["on"] = json!(false));
    first.unplug().await;
    hub.until_it_is(LIGHT, "off").await?;
    // And back again. Commands go where the strip is now.
    first.plug_in_again().await?;
    second.unplug().await;
    hub.until_it_is(LIGHT, "unavailable").await?;
    hub.until_it_is(LIGHT, "on").await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    assert_eq!(first.commands().len(), 1);
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.stop().await
}

/// Each pause is longer than the one before. A busy computer asks less often,
/// never more.
#[tokio::test]
async fn a_strip_that_is_not_there_is_asked_less_and_less() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    // One that is only busy would be asked again at once.
    strip.says("/json/si", Says::Text(404, String::new()));
    let hub = Hub::with(&[&strip])?;
    // 10, 20 and 40 milliseconds, and then 80 each time.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let asked = strip.times("GET /json/si");
    assert!(asked <= 9, "{asked}");
    // The same for a line.
    strip.is_well();
    strip.says("/ws", Says::Text(503, String::new()));
    hub.until_it_is(LIGHT, "on").await?;
    let before = strip.times("GET /ws");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let asked = strip.times("GET /ws") - before;
    assert!(asked <= 9, "{asked}");
    hub.stop().await
}

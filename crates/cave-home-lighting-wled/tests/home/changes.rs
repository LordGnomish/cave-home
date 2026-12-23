// SPDX-License-Identifier: Apache-2.0
//! The home follows what somebody does in the app.

use crate::strip::{Says, Strip, kitchen, television};
use crate::support::{Changes, Hub, TestResult, call, impatient, quick};
use cave_home_lighting_wled::home::Pace;
use serde_json::json;
use std::time::Duration;
use tokio::runtime::Builder;

const LIGHT: &str = "light.television";

/// So long that a test would notice.
const NEVER: Duration = Duration::from_secs(3600);

/// The strip tells by itself: nobody asks it.
#[tokio::test]
async fn what_somebody_does_in_the_app_is_told_over_the_line() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let pace = Pace {
        poll: NEVER,
        heartbeat: NEVER,
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    strip.app(|model| model.state["on"] = json!(false));
    hub.until_it_is(LIGHT, "off").await?;
    strip.app(|model| {
        model.state["on"] = json!(true);
        model.state["seg"][0]["fx"] = json!(3);
        model.state["seg"][0]["sx"] = json!(7);
        model.state["seg"][0]["pal"] = json!(2);
        model.state["seg"][0]["ix"] = json!(8);
    });
    hub.until_it_has(LIGHT, "effect", json!("Candle")).await?;
    for (id, state) in [
        ("select.television_color_palette", "Woods"),
        ("number.television_speed", "7"),
        ("number.television_intensity", "8"),
    ] {
        assert_eq!(hub.state(id).as_deref(), Some(state));
    }
    assert_eq!(strip.times("GET /json/si"), 1);
    hub.stop().await
}

/// Some builds have no WebSocket. They are asked again and again.
#[tokio::test]
async fn a_strip_that_does_not_tell_is_asked() -> TestResult {
    let mut model = television();
    model.info["ws"] = json!(-1);
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.with(|model| model.state["on"] = json!(false));
    hub.until_it_is(LIGHT, "off").await?;
    assert_eq!(strip.times("GET /ws"), 0);
    hub.stop().await
}

/// An automation must not take the same state for a change.
#[tokio::test]
async fn a_state_that_has_not_changed_is_not_reported() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::empty()?;
    let mut repeated = Changes::repeated(&hub.home);
    let mut changes = Changes::of(&hub.home);
    let mut hub = hub;
    let pace = Pace {
        heartbeat: Duration::from_millis(5),
        ..quick()
    };
    hub.look_after(&[&strip], pace, cave_home_lighting_wled::Lang::En)?;
    strip.is_asked(r#"line {"v":true}"#, 5).await?;
    strip.app(|model| model.state["on"] = json!(false));
    hub.until_it_is(LIGHT, "off").await?;
    assert_eq!(repeated.so_far(LIGHT).len(), 0);
    let states = changes.so_far(LIGHT);
    let states: Vec<_> = states.iter().map(|state| state["state"].clone()).collect();
    assert_eq!(states, ["unknown", "on", "off"]);
    hub.stop().await
}

/// A strip has room for a few lines only and closes the oldest one. It is
/// there all the same.
#[tokio::test]
async fn a_line_that_is_closed_is_opened_again() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    let mut changes = Changes::of(&hub.home);
    for count in 1..4 {
        strip.line(count).await?;
        strip.hang_up();
    }
    strip.line(4).await?;
    strip.app(|model| model.state["bri"] = json!(3));
    hub.until_it_has(LIGHT, "brightness", json!(3)).await?;
    let changes = changes.so_far(LIGHT);
    assert!(
        changes.iter().all(|state| state["state"] == json!("on")),
        "{changes:?}"
    );
    hub.stop().await
}

/// While there is no line the strip is asked, so nothing is missed.
#[tokio::test]
async fn a_strip_without_a_line_is_asked_until_there_is_one() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    strip.says("/ws", Says::Text(503, String::new()));
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.is_asked("GET /ws", 3).await?;
    strip.with(|model| model.state["on"] = json!(false));
    hub.until_it_is(LIGHT, "off").await?;
    strip.is_well();
    strip.line(1).await?;
    hub.stop().await
}

/// The other end can be gone without a word. Then nothing comes over the line,
/// and the strip is asked whether it is there.
#[tokio::test]
async fn a_line_on_which_nothing_comes_is_given_up() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    strip.says("line", Says::Nothing);
    strip.line(2).await?;
    strip.is_well();
    strip.app(|model| model.state["on"] = json!(false));
    hub.until_it_is(LIGHT, "off").await?;
    hub.stop().await
}

/// Somebody else's words on the line are no state.
#[tokio::test]
async fn what_is_no_state_changes_nothing() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    let before = hub.attributes(LIGHT);
    let mut changes = Changes::of(&hub.home);
    for text in [
        "",
        "{",
        "pong",
        r#"{"success":true}"#,
        r#"{"error":3}"#,
        r#"{"state":{"on":4}}"#,
    ] {
        strip.tell(text);
    }
    strip.app(|model| model.state["bri"] = json!(9));
    hub.until_it_has(LIGHT, "brightness", json!(9)).await?;
    assert_eq!(changes.so_far(LIGHT).len(), 1);
    assert_ne!(hub.attributes(LIGHT), before);
    assert_eq!(strip.lines(), 1);
    hub.stop().await
}

/// It had no memory for what it wanted to say. It is asked a moment later, and
/// left alone if that does not help.
#[tokio::test]
async fn a_strip_that_could_not_say_something_is_asked_once() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let pace = Pace {
        poll: NEVER,
        heartbeat: NEVER,
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    let (no_time, question) = (r#"{"error":3}"#, r#"line {"v":true}"#);
    for brightness in [9, 10] {
        strip.with(|model| model.state["bri"] = json!(brightness));
        strip.tell(no_time);
        hub.until_it_has(LIGHT, "brightness", json!(brightness))
            .await?;
    }
    assert_eq!(strip.times(question), 2);
    strip.says("line", Says::Text(200, no_time.to_owned()));
    strip.tell(no_time);
    strip.is_asked(question, 3).await?;
    // Its answer was the same once more, and nothing comes of that.
    strip.app(|model| model.state["bri"] = json!(11));
    hub.until_it_has(LIGHT, "brightness", json!(11)).await?;
    strip.is_well();
    strip.app(|model| model.state["bri"] = json!(12));
    hub.until_it_has(LIGHT, "brightness", json!(12)).await?;
    assert_eq!(strip.times(question), 3);
    hub.stop().await
}

/// What a strip does not speak of is as it was.
#[tokio::test]
async fn a_state_without_the_parts_leaves_them_as_they_are() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    // No older answer is on its way when it says something.
    let pace = Pace {
        poll: NEVER,
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is("light.kitchen_main", "on").await?;
    strip.line(1).await?;
    strip.app(|model| model.state["ps"] = json!(2));
    hub.until_it_is("select.kitchen_preset", "Dinner").await?;
    let before = hub.shown();
    strip.tell(r#"{"state":{"on":true,"bri":9}}"#);
    hub.until_it_has("light.kitchen_main", "brightness", json!(9))
        .await?;
    assert_eq!(hub.shown(), before);
    hub.stop().await
}

/// The home hears of both at once, because its computer was busy with something
/// else. What the strip has said before its answer is older than the answer.
#[tokio::test]
async fn an_answer_counts_more_than_what_was_said_before_it() -> TestResult {
    let mut model = television();
    model.tells_first = Some(77);
    // Another computer, which is not busy.
    let elsewhere = Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let strip = elsewhere.spawn(Strip::plug_in(model)).await??;
    let pace = Pace {
        poll: NEVER,
        heartbeat: NEVER,
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    strip.answers_commands(false);
    let brighter = json!({ "entity_id": LIGHT, "brightness": 100 });
    let command = tokio::spawn(call(hub.home.clone(), "light.turn_on".to_owned(), brighter));
    strip.is_asked("POST /json/state", 1).await?;
    strip.answers_commands(true);
    std::thread::sleep(Duration::from_millis(200));
    command.await??;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(100));
    hub.stop().await?;
    elsewhere.shutdown_background();
    Ok(())
}

/// More than a strip can say.
#[tokio::test]
async fn a_message_that_is_too_large_ends_the_line_and_nothing_else() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    let mut changes = Changes::of(&hub.home);
    let large = json!({ "state": { "on": false, "bri": 1, "x": "x".repeat(300_000) } });
    strip.tell(&large.to_string());
    strip.line(2).await?;
    assert_eq!(hub.state(LIGHT).as_deref(), Some("on"));
    assert_eq!(changes.so_far(LIGHT).len(), 0);
    hub.stop().await
}

/// A strip that tells by itself is not asked as well.
#[tokio::test]
async fn a_strip_with_a_line_is_left_in_peace() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let pace = Pace {
        poll: Duration::from_millis(1),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    strip.line(1).await?;
    strip.app(|model| model.state["on"] = json!(false));
    hub.until_it_is(LIGHT, "off").await?;
    // The question that was on its way is the last one.
    let asked = strip.times("GET /json/si") + 1;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(strip.times("GET /json/si") <= asked);
    hub.stop().await
}

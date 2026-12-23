// SPDX-License-Identifier: Apache-2.0
//! What the home asks of a strip.

use crate::strip::{Says, Strip, kitchen, television};
use crate::support::{Changes, Hub, TestResult, call, impatient, within};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::task::JoinSet;

const LIGHT: &str = "light.television";
const COMMAND: &str = "POST /json/state";

#[tokio::test]
async fn the_services_of_the_home_switch_a_strip() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    // The strip has said so before anybody heard that it is done.
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.call("light.toggle", LIGHT, json!({})).await?;
    assert_eq!(hub.state(LIGHT).as_deref(), Some("on"));
    hub.call("light.turn_on", LIGHT, json!({ "brightness": 40 }))
        .await?;
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(40));
    assert_eq!(
        strip.commands(),
        [
            json!({ "on": false, "v": true }),
            json!({ "on": true, "v": true, "seg": [{ "id": 0, "on": true }] }),
            json!({ "on": true, "bri": 40, "v": true, "seg": [{ "id": 0, "on": true, "bri": 255 }] }),
        ]
    );
    hub.stop().await
}

#[tokio::test]
async fn a_part_and_the_whole_strip_are_switched_apart() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    hub.call("light.turn_off", "light.kitchen_sink", json!({}))
        .await?;
    assert_eq!(hub.state("light.kitchen_sink").as_deref(), Some("off"));
    assert_eq!(hub.state("light.kitchen").as_deref(), Some("on"));
    let dim = json!({ "brightness": 9 });
    hub.call("light.turn_on", "light.kitchen_main", dim.clone())
        .await?;
    hub.call("light.turn_on", "light.kitchen", dim).await?;
    assert_eq!(hub.attribute("light.kitchen_main", "brightness"), json!(9));
    assert_eq!(
        strip.commands(),
        [
            json!({ "v": true, "seg": [{ "id": 1, "on": false }] }),
            json!({ "on": true, "bri": 9, "v": true }),
            json!({ "v": true, "seg": [{ "id": 0, "on": true, "bri": 9 }] }),
        ]
    );
    hub.stop().await
}

/// The strip has a mind of its own, a limit for its power say.
#[tokio::test]
async fn the_home_shows_what_the_strip_says_and_not_what_it_was_told() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut changes = Changes::of(&hub.home);
    let command = call(
        hub.home.clone(),
        "light.turn_on".to_owned(),
        json!({ "entity_id": LIGHT, "brightness": 200 }),
    );
    let command = tokio::spawn(command);
    strip.is_asked(COMMAND, 1).await?;
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(128));
    assert_eq!(changes.so_far(LIGHT).len(), 0);
    assert!(!command.is_finished());
    let mut answer = strip.with(|model| model.state.clone());
    answer["bri"] = json!(77);
    strip.says("/json/state", Says::Text(200, answer.to_string()));
    let second = json!({ "brightness": 201 });
    strip.answers_commands(true);
    within("the first one", command).await???;
    hub.call("light.turn_on", LIGHT, second).await?;
    let shown = changes.so_far(LIGHT);
    let last = shown.last().ok_or("nothing has changed")?;
    assert_eq!(last["attributes"]["brightness"], json!(77));
    hub.stop().await
}

/// The answer says only that it is done. How it is then has to be asked.
#[tokio::test]
async fn a_strip_that_only_says_that_it_is_done_is_asked_how_it_is() -> TestResult {
    let mut model = television();
    model.is_verbose = false;
    model.tells = false;
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    hub.until_it_is(LIGHT, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_strip_that_does_not_take_a_command_says_so_to_the_caller() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    for says in [
        Says::Text(200, r#"{"error":3}"#.to_owned()),
        Says::Text(503, r#"{"error":3}"#.to_owned()),
        Says::Text(200, "<html>".to_owned()),
        Says::Text(200, "x".repeat(300_000)),
        Says::Raw(b"nonsense\r\n\r\n".to_vec()),
        Says::Raw(b"HTTP/1.1 200 X\r\nContent-Length: 900\r\n\r\n{".to_vec()),
    ] {
        strip.says("/json/state", says);
        let why = hub.refused("light.turn_off", LIGHT, json!({})).await?;
        assert!(why.contains("it did not take the command"), "{why}");
        assert_eq!(hub.state(LIGHT).as_deref(), Some("on"));
    }
    strip.is_well();
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.stop().await
}

#[tokio::test]
async fn a_strip_that_does_not_answer_a_command_says_so_to_the_caller() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.says("/json/state", Says::Nothing);
    let why = hub.refused("light.turn_off", LIGHT, json!({})).await?;
    assert!(why.contains("it does not answer"), "{why}");
    // It is there: it says how it is.
    strip.is_well();
    hub.until_it_is(LIGHT, "on").await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    hub.stop().await
}

/// A finger on the slider: fifty times another brightness while the strip is
/// busy with the first one.
#[tokio::test]
async fn of_a_finger_on_the_slider_the_strip_hears_the_end() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut finger = JoinSet::new();
    for brightness in 1..=50 {
        let data = json!({ "entity_id": LIGHT, "brightness": brightness });
        finger.spawn(call(hub.home.clone(), "light.turn_on".to_owned(), data));
        if brightness == 1 {
            strip.is_asked(COMMAND, 1).await?;
        }
        // The next one comes after this one.
        tokio::task::yield_now().await;
    }
    // The effect goes behind all of them: it comes when they are sorted.
    let effect = json!({ "entity_id": LIGHT, "effect": "Candle" });
    finger.spawn(call(hub.home.clone(), "wled.turn_on".to_owned(), effect));
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    strip.answers_commands(true);
    while let Some(done) = within("the end of the finger", finger.join_next()).await? {
        // Everybody hears that it is done.
        done??;
    }
    let commands = strip.commands();
    let brightness: Vec<&Value> = commands
        .iter()
        .filter_map(|command| command.get("bri"))
        .collect();
    assert_eq!(brightness, [&json!(1), &json!(50)], "{commands:?}");
    assert_eq!(commands.len(), 3);
    assert_eq!(strip.most_at_once(), 1);
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(50));
    assert_eq!(hub.attribute(LIGHT, "effect"), json!("Candle"));
    hub.stop().await
}

/// Two people want different things at the same time, and a third one uses the
/// app.
#[tokio::test]
async fn what_two_people_want_at_once_is_all_done() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    let sink = |data| hub.call("wled.turn_on", "light.kitchen_sink", data);
    let shelf = |data| hub.call("wled.turn_on", "light.kitchen", data);
    let one = async {
        for brightness in 1..=20 {
            sink(json!({ "brightness": brightness })).await?;
        }
        sink(json!({ "effect": "Blink" })).await
    };
    let other = async {
        for speed in 1..=20 {
            shelf(json!({ "speed": speed })).await?;
        }
        shelf(json!({ "palette": "Sea" })).await
    };
    let app = async {
        for brightness in 1..=20 {
            strip.app(|model| model.state["bri"] = json!(brightness));
            tokio::task::yield_now().await;
        }
    };
    let (one, other, ()) = tokio::join!(one, other, app);
    one?;
    other?;
    hub.until_it_has("light.kitchen_main", "brightness", json!(20))
        .await?;
    hub.until_it_has("light.kitchen_sink", "brightness", json!(20))
        .await?;
    hub.until_it_has("light.kitchen_sink", "effect", json!("Blink"))
        .await?;
    hub.until_it_has("light.kitchen", "speed", json!(20))
        .await?;
    hub.until_it_has("light.kitchen", "palette", json!("Sea"))
        .await?;
    assert_eq!(strip.most_at_once(), 1);
    assert_eq!(strip.commands().len(), 42);
    hub.stop().await
}

/// Different kinds of wishes wait for each other, in their order.
#[tokio::test]
async fn wishes_that_leave_something_behind_are_all_done() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    let wishes = [
        ("wled.turn_on", json!({ "brightness": 11 })),
        ("wled.turn_on", json!({ "effect": "Candle" })),
        ("light.turn_off", json!({})),
        ("wled.turn_on", json!({ "effect": "Blink" })),
        ("light.turn_on", json!({})),
        ("light.turn_off", json!({})),
    ];
    for (service, mut data) in wishes {
        data["entity_id"] = json!(LIGHT);
        people.spawn(call(hub.home.clone(), service.to_owned(), data));
        strip.is_asked(COMMAND, 1).await?;
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }
    strip.answers_commands(true);
    while let Some(done) = within("all of them", people.join_next()).await? {
        done??;
    }
    // The first one was on its way; `Blink` covers `Candle`, and what is off at
    // the end need not go off and on before.
    let commands = strip.commands();
    let effects: Vec<Value> = commands
        .iter()
        .map(|command| command["seg"][0]["fx"].clone())
        .collect();
    assert_eq!(
        effects,
        [Value::Null, json!(1), Value::Null],
        "{commands:?}"
    );
    assert_eq!(commands[2], json!({ "on": false, "v": true }));
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.stop().await
}

/// Whoever wanted it has gone. The lamp does not go on by itself later.
#[tokio::test]
async fn a_wish_nobody_waits_for_is_not_done() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let data = |value: Value| {
        let mut data = value;
        data["entity_id"] = json!(LIGHT);
        data
    };
    let service = || "wled.turn_on".to_owned();
    let first = tokio::spawn(call(
        hub.home.clone(),
        service(),
        data(json!({ "speed": 1 })),
    ));
    strip.is_asked(COMMAND, 1).await?;
    let second = tokio::spawn(call(
        hub.home.clone(),
        service(),
        data(json!({ "intensity": 2 })),
    ));
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    second.abort();
    let _ = second.await;
    strip.answers_commands(true);
    within("the first one", first).await???;
    hub.call("wled.turn_on", LIGHT, json!({ "effect": "Blink" }))
        .await?;
    let commands = strip.commands();
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert!(
        commands
            .iter()
            .all(|command| command["seg"][0].get("ix").is_none())
    );
    hub.stop().await
}

/// A command waits for the strip and not for the file with the presets.
#[tokio::test]
async fn a_strip_that_loses_power_during_a_command_says_so() -> TestResult {
    let mut strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    for speed in ["speed", "intensity"] {
        let data = json!({ "entity_id": LIGHT, speed: 3 });
        people.spawn(call(hub.home.clone(), "wled.turn_on".to_owned(), data));
    }
    strip.is_asked(COMMAND, 1).await?;
    tokio::time::sleep(Duration::from_millis(20)).await;
    strip.unplug().await;
    while let Some(done) = within("both", people.join_next()).await? {
        let why = done?.err().ok_or("it has worked")?.to_string();
        assert!(why.contains("it does not answer"), "{why}");
    }
    hub.until_it_is(LIGHT, "unavailable").await?;
    hub.stop().await
}

/// Nobody waits for each of them in turn when the strip is silent.
#[tokio::test]
async fn a_silent_strip_is_not_told_what_waits() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is(LIGHT, "on").await?;
    for path in ["/json/state", "/json/si"] {
        strip.says(path, Says::Nothing);
    }
    let speed = hub.refused("wled.turn_on", LIGHT, json!({ "speed": 1 }));
    let effect = hub.refused("wled.turn_on", LIGHT, json!({ "effect": "Blink" }));
    let (speed, effect) = tokio::join!(speed, effect);
    assert!(speed?.contains("it does not answer"));
    assert!(effect?.contains("it does not answer"));
    assert_eq!(strip.commands().len(), 1);
    hub.until_it_is(LIGHT, "unavailable").await?;
    hub.stop().await
}

/// The same wish for two parts is two wishes.
#[tokio::test]
async fn a_wish_for_one_part_does_not_cover_that_for_another() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    for id in ["light.kitchen_main", "light.kitchen", "light.kitchen_sink"] {
        let data = json!({ "entity_id": id, "brightness": 7 });
        people.spawn(call(hub.home.clone(), "light.turn_on".to_owned(), data));
        strip.is_asked(COMMAND, 1).await?;
    }
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    strip.answers_commands(true);
    while let Some(done) = within("all of them", people.join_next()).await? {
        done??;
    }
    for id in ["light.kitchen_main", "light.kitchen", "light.kitchen_sink"] {
        assert_eq!(hub.attribute(id, "brightness"), json!(7), "{id}");
    }
    hub.stop().await
}

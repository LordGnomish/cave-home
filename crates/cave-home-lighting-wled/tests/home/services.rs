// SPDX-License-Identifier: Apache-2.0
//! Colors, effects, transitions and saved looks, for which the services of the
//! home have no words yet.

use crate::strip::{Strip, kitchen, television};
use crate::support::{Hub, TestResult};
use serde_json::{Value, json};

const TV: &str = "light.television";

/// What the only part of the television is told by `data`.
async fn told(data: Value) -> Result<Value, crate::support::TestError> {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "on").await?;
    hub.call("wled.turn_on", TV, data).await?;
    hub.stop().await?;
    strip.commands().pop().ok_or_else(|| "no command".into())
}

#[tokio::test]
async fn everything_can_be_set_at_once() -> TestResult {
    let data = json!({
        "brightness_pct": 50, "rgb_color": [1, 2, 3], "effect": "candle", "palette": "Sea",
        "speed": "7", "intensity": 8, "transition": 1.5,
    });
    let part = json!({ "id": 0, "on": true, "bri": 255, "col": [[1, 2, 3, 0]], "fx": 3, "pal": 1,
                       "sx": 7, "ix": 8 });
    // Half of 255 is between two numbers, and the even one is taken.
    let expected = json!({ "on": true, "bri": 128, "tt": 15, "v": true, "seg": [part] });
    assert_eq!(told(data).await?, expected);
    Ok(())
}

#[tokio::test]
async fn on_with_no_light_at_all_is_off() -> TestResult {
    let off = json!({ "on": false, "tt": 0, "v": true });
    let data = json!({ "brightness": 0, "transition": 0, "speed": 3 });
    assert_eq!(told(data).await?, off);
    Ok(())
}

#[tokio::test]
async fn a_strip_can_take_its_time_to_go_off() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "on").await?;
    hub.call("wled.turn_off", TV, json!({ "transition": 65 }))
        .await?;
    assert_eq!(hub.state(TV).as_deref(), Some("off"));
    assert_eq!(
        strip.commands(),
        [json!({ "on": false, "tt": 650, "v": true })]
    );
    hub.stop().await
}

/// Colors for strips with and without white lights.
#[tokio::test]
async fn a_color_is_told_in_the_lights_the_strip_has() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (shelf, sink) = ("light.kitchen", "light.kitchen_sink");
    hub.until_it_is(sink, "on").await?;
    let color = |place: usize| strip.with(|model| model.state["seg"][place]["col"][0].clone());
    hub.call(
        "wled.turn_on",
        shelf,
        json!({ "rgb_color": [255, 255, 255] }),
    )
    .await?;
    assert_eq!(color(0), json!([0, 0, 0, 255]));
    hub.call("wled.turn_on", shelf, json!({ "rgbw_color": [1, 2, 3, 4] }))
        .await?;
    assert_eq!(color(0), json!([1, 2, 3, 4]));
    assert_eq!(hub.attribute(shelf, "rgbw_color"), json!([1, 2, 3, 4]));
    // White is white, whatever color there was.
    hub.call("wled.turn_on", sink, json!({ "color_temp_kelvin": 2700 }))
        .await?;
    assert_eq!(color(1), json!([0, 0, 0, 255]));
    assert_eq!(
        strip.with(|model| model.state["seg"][1]["cct"].clone()),
        json!(39)
    );
    assert_eq!(hub.attribute(sink, "color_mode"), json!("color_temp"));
    assert_eq!(hub.attribute(sink, "color_temp_kelvin"), json!(2693));
    // A strip that speaks of its white in Kelvin is told in Kelvin.
    strip.app(|model| model.state["seg"][1]["cct"] = json!(3000));
    hub.until_it_has(sink, "color_temp_kelvin", json!(3000))
        .await?;
    hub.call("wled.turn_on", sink, json!({ "color_temp_kelvin": 2700 }))
        .await?;
    assert_eq!(hub.attribute(sink, "color_temp_kelvin"), json!(2700));
    hub.stop().await?;
    let mixed = told(json!({ "rgbw_color": [255, 0, 0, 255] })).await?;
    assert_eq!(mixed["seg"][0]["col"], json!([[255, 128, 128, 0]]));
    Ok(())
}

#[tokio::test]
async fn what_a_strip_cannot_do_is_said_before_anything_is_done() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let tv = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip, &tv])?;
    hub.until_it_is("light.kitchen_main", "on").await?;
    hub.until_it_is(TV, "on").await?;
    for (id, data, expected) in [
        (
            "light.kitchen",
            json!({ "effect": "Rainbow road" }),
            "no effect with the name `Rainbow road`",
        ),
        ("light.kitchen", json!({ "effect": "RSVD" }), "no effect"),
        (
            "light.kitchen",
            json!({ "palette": "Mud" }),
            "no palette with the name `Mud`",
        ),
        (
            "light.kitchen",
            json!({ "color_temp_kelvin": 3000 }),
            "warmer or colder",
        ),
        (
            "light.kitchen_main",
            json!({ "effect": "Solid" }),
            "cannot do that",
        ),
        (
            "light.kitchen_main",
            json!({ "rgb_color": [1, 2, 3] }),
            "cannot do that",
        ),
        (
            "light.kitchen_main",
            json!({ "palette": "Sea" }),
            "cannot do that",
        ),
        (
            "light.kitchen_main",
            json!({ "speed": 1 }),
            "cannot do that",
        ),
        (
            "light.kitchen_main",
            json!({ "intensity": 1 }),
            "cannot do that",
        ),
        (
            "select.kitchen_preset",
            json!({ "brightness": 3 }),
            "cannot do that",
        ),
    ] {
        let why = hub.refused("wled.turn_on", id, data).await?;
        assert!(why.contains(expected) && why.contains(id), "{why}");
    }
    strip.app(|model| model.info["leds"]["seglc"] = json!([2, 7]));
    hub.until_it_has("light.kitchen", "color_mode", json!("brightness"))
        .await?;
    let color = json!({ "rgb_color": [1, 2, 3] });
    let why = hub.refused("wled.turn_on", "light.kitchen", color).await?;
    assert!(why.contains("it has no colors"), "{why}");
    assert!(strip.commands().is_empty());
    // One that can is asked all the same, and one that is not there is left
    // out.
    let several = "light.kitchen_sink, light.kitchen_main, light.attic";
    let why = hub
        .refused("wled.turn_on", several, json!({ "effect": "Blink" }))
        .await?;
    assert!(!why.contains("sink") && !why.contains("attic"), "{why}");
    assert_eq!(
        hub.attribute("light.kitchen_sink", "effect"),
        json!("Blink")
    );
    hub.stop().await
}

#[tokio::test]
async fn a_call_that_makes_no_sense_is_refused() -> TestResult {
    let hub = Hub::with(&[])?;
    let on = "wled.turn_on";
    for (service, data) in [
        (on, json!({ "flash": "long" })),
        (on, json!({ "option": "x" })),
        (on, json!({ "brightness": 256 })),
        (on, json!({ "brightness": -1 })),
        (on, json!({ "brightness": "bright" })),
        (on, json!({ "brightness": 1, "brightness_pct": 1 })),
        (on, json!({ "brightness_pct": 101 })),
        (on, json!({ "rgb_color": [1, 2] })),
        (on, json!({ "rgb_color": [1, 2, 256] })),
        (on, json!({ "rgb_color": "red" })),
        (on, json!({ "rgbw_color": [1, 2, 3] })),
        (
            on,
            json!({ "rgb_color": [1, 2, 3], "color_temp_kelvin": 3000 }),
        ),
        (on, json!({ "effect": 7 })),
        (on, json!({ "effect": " " })),
        (on, json!({ "palette": ["Sea"] })),
        (on, json!({ "speed": 300 })),
        (on, json!({ "intensity": null })),
        (on, json!({ "transition": 66 })),
        (on, json!({ "transition": "NaN" })),
        ("wled.turn_off", json!({ "brightness": 1 })),
        ("wled.select_option", json!({})),
        (
            "wled.select_option",
            json!({ "option": "x", "transition": 1 }),
        ),
    ] {
        let why = hub.refused(service, "light.x", data.clone()).await?;
        assert!(why.contains(service), "{data}: {why}");
    }
    for id in ["", "light", "light.x,", "all"] {
        let why = hub.refused(on, id, json!({})).await?;
        assert!(why.contains("which is no entity id"), "{id}: {why}");
    }
    let services = hub.home.services();
    let without = services.call("wled", "turn_on", Some(json!({})), None, false);
    let why = without.await.err().ok_or("it has worked")?.to_string();
    assert!(why.contains("needs an `entity_id`"), "{why}");
    hub.stop().await
}

#[tokio::test]
async fn a_saved_look_is_chosen_by_its_name() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (presets, playlists) = ("select.kitchen_preset", "select.kitchen_playlist");
    hub.until_it_is(playlists, "unknown").await?;
    hub.call("wled.select_option", presets, json!({ "option": "Dinner" }))
        .await?;
    assert_eq!(hub.state(presets).as_deref(), Some("Dinner"));
    assert_eq!(hub.attribute("light.kitchen_main", "brightness"), json!(30));
    hub.call(
        "wled.select_option",
        playlists,
        json!({ "option": "Party" }),
    )
    .await?;
    assert_eq!(hub.state(playlists).as_deref(), Some("Party"));
    assert_eq!(
        strip.commands(),
        [json!({ "ps": 2, "v": true }), json!({ "ps": 3, "v": true })]
    );
    let choose = json!({ "option": "Party" });
    let why = hub
        .refused("wled.select_option", presets, choose.clone())
        .await?;
    assert!(why.contains("there is no `Party` to choose"), "{why}");
    let why = hub
        .refused("wled.select_option", "light.kitchen", choose)
        .await?;
    assert!(why.contains("cannot do that"), "{why}");
    hub.stop().await
}

/// The part is gone while a wish for it waits.
#[tokio::test]
async fn a_wish_for_a_part_that_is_gone_makes_no_new_part() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    strip.line(1).await?;
    strip.answers_commands(false);
    let first = json!({ "entity_id": "light.kitchen", "speed": 1 });
    let second = json!({ "entity_id": "light.kitchen_sink", "speed": 2 });
    let service = || "wled.turn_on".to_owned();
    let first = tokio::spawn(crate::support::call(hub.home.clone(), service(), first));
    strip.is_asked("POST /json/state", 1).await?;
    let second = tokio::spawn(crate::support::call(hub.home.clone(), service(), second));
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    strip.app(|model| {
        if let Some(parts) = model.state["seg"].as_array_mut() {
            parts.pop();
        }
    });
    hub.until_it_is("light.kitchen_sink", "unavailable").await?;
    strip.answers_commands(true);
    first.await??;
    let why = second.await?.err().ok_or("it has worked")?.to_string();
    assert!(why.contains("not there any more"), "{why}");
    assert_eq!(strip.commands().len(), 1);
    hub.stop().await
}

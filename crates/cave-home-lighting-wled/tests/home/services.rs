// SPDX-License-Identifier: Apache-2.0
//! Colors, effects, palettes, the night light and saved looks, by the services
//! of the home, and `wled.effect` for an effect with everything it is made of.

use crate::strip::{Strip, kitchen, television};
use crate::support::{Hub, TestResult, call};
use serde_json::{Value, json};

const TV: &str = "light.television";
const PALETTE: &str = "select.television_color_palette";
const SPEED: &str = "number.television_speed";

/// What the television is told when `service` is called for `id`.
async fn told(
    service: &str,
    id: &str,
    data: Value,
) -> Result<Vec<Value>, crate::support::TestError> {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "on").await?;
    hub.call(service, id, data).await?;
    hub.stop().await?;
    Ok(strip.commands())
}

#[tokio::test]
async fn a_light_takes_everything_at_once() -> TestResult {
    let data = json!({
        "brightness_pct": 50, "rgb_color": [1, 2, 3], "effect": "candle", "transition": 1.5,
    });
    let part = json!({ "id": 0, "on": true, "bri": 255, "col": [[1, 2, 3, 0]], "fx": 3 });
    // Half of 255 is between two numbers, and the even one is taken.
    let expected = json!({ "on": true, "bri": 128, "tt": 15, "v": true, "seg": [part] });
    assert_eq!(told("light.turn_on", TV, data).await?, [expected]);
    Ok(())
}

#[tokio::test]
async fn on_with_no_light_at_all_is_off() -> TestResult {
    let off = json!({ "on": false, "tt": 0, "v": true });
    let data = json!({ "brightness": 0, "transition": 0 });
    assert_eq!(told("light.turn_on", TV, data).await?, [off]);
    Ok(())
}

/// A strip takes no longer than 65.5 seconds, and counts in tenths.
#[tokio::test]
async fn a_strip_can_take_its_time_to_go_off() -> TestResult {
    for (seconds, tenths) in [(65.0, 650), (600.0, 655), (0.25, 2), (0.35, 4)] {
        let data = json!({ "transition": seconds });
        let off = json!({ "on": false, "tt": tenths, "v": true });
        assert_eq!(told("light.turn_off", TV, data).await?, [off], "{seconds}");
    }
    Ok(())
}

/// Colors for strips with and without white lights. The home finds the way the
/// strip knows.
#[tokio::test]
async fn a_color_is_told_in_the_lights_the_strip_has() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (shelf, sink) = ("light.kitchen", "light.kitchen_sink");
    hub.until_it_is(sink, "on").await?;
    let on = "light.turn_on";
    let color = |place: usize| strip.with(|model| model.state["seg"][place]["col"][0].clone());
    hub.call(on, shelf, json!({ "rgb_color": [255, 255, 255] }))
        .await?;
    assert_eq!(color(0), json!([0, 0, 0, 255]));
    hub.call(on, shelf, json!({ "rgbw_color": [1, 2, 3, 4] }))
        .await?;
    assert_eq!(color(0), json!([1, 2, 3, 4]));
    assert_eq!(hub.attribute(shelf, "rgbw_color"), json!([1, 2, 3, 4]));
    assert_eq!(hub.attribute(shelf, "rgb_color"), json!([3, 3, 4]));
    assert_eq!(hub.attribute(shelf, "hs_color"), json!([240.0, 25.0]));
    assert_eq!(hub.attribute(shelf, "xy_color"), json!([0.301, 0.295]));
    // White is white, whatever color there was.
    hub.call(on, sink, json!({ "color_temp_kelvin": 2700 }))
        .await?;
    assert_eq!(color(1), json!([0, 0, 0, 255]));
    assert_eq!(
        strip.with(|model| model.state["seg"][1]["cct"].clone()),
        json!(39)
    );
    assert_eq!(hub.attribute(sink, "color_mode"), json!("color_temp"));
    assert_eq!(hub.attribute(sink, "color_temp_kelvin"), json!(2693));
    assert_eq!(hub.attribute(sink, "rgb_color"), json!([255, 166, 87]));
    assert_eq!(hub.attribute(sink, "hs_color"), json!([28.41, 65.947]));
    assert_eq!(hub.attribute(sink, "xy_color"), json!([0.526, 0.387]));
    // A strip that speaks of its white in Kelvin is told in Kelvin.
    strip.app(|model| model.state["seg"][1]["cct"] = json!(3000));
    hub.until_it_has(sink, "color_temp_kelvin", json!(3000))
        .await?;
    hub.call(on, sink, json!({ "color_temp_kelvin": 2700 }))
        .await?;
    assert_eq!(hub.attribute(sink, "color_temp_kelvin"), json!(2700));
    hub.stop().await?;
    for (data, expected) in [
        (
            json!({ "rgbw_color": [255, 0, 0, 255] }),
            [255, 128, 128, 0],
        ),
        (json!({ "color_temp_kelvin": 3000 }), [255, 177, 110, 0]),
    ] {
        let mixed = told(on, TV, data).await?;
        assert_eq!(mixed[0]["seg"][0]["col"], json!([expected]));
    }
    // Without lights for it, white is what all colors make together.
    for bits in [4, 5] {
        let mut model = television();
        model.info["leds"]["seglc"] = json!([bits]);
        let strip = Strip::plug_in(model).await?;
        let hub = Hub::with(&[&strip])?;
        hub.until_it_is(TV, "on").await?;
        hub.call(on, TV, json!({ "color_temp_kelvin": 3000 }))
            .await?;
        let told = strip.commands();
        let part = json!({ "id": 0, "on": true, "col": [[255, 255, 255, 0]], "cct": 56 });
        assert_eq!(told[0]["seg"], json!([part]), "{bits}");
        assert_eq!(hub.attribute(TV, "color_mode"), json!("color_temp"));
        assert_eq!(hub.attribute(TV, "color_temp_kelvin"), json!(2995));
        hub.stop().await?;
    }
    Ok(())
}

/// Between two numbers it is the even one, as in Home Assistant.
#[tokio::test]
async fn a_color_with_white_is_the_one_that_home_assistant_shows() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "on").await?;
    strip.app(|model| {
        model.info["leds"]["seglc"] = json!([3]);
        model.state["seg"][0]["col"][0] = json!([0, 0, 51, 255]);
    });
    hub.until_it_has(TV, "rgbw_color", json!([0, 0, 51, 255]))
        .await?;
    assert_eq!(hub.attribute(TV, "rgb_color"), json!([212, 212, 255]));
    hub.stop().await
}

/// Each of them is an entity of its own, and none of them is a reason for the
/// light to go on.
#[tokio::test]
async fn a_palette_a_speed_and_an_intensity_are_set_one_by_one() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    strip.with(|model| model.state["on"] = json!(false));
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "off").await?;
    let intensity = "number.television_intensity";
    for (service, id, data, state) in [
        (
            "select.select_option",
            PALETTE,
            json!({ "option": "Woods" }),
            "Woods",
        ),
        ("select.select_next", PALETTE, json!({}), "Default"),
        ("number.set_value", SPEED, json!({ "value": 7.9 }), "7"),
        (
            "number.set_value",
            intensity,
            json!({ "value": "255" }),
            "255",
        ),
    ] {
        hub.call(service, id, data).await?;
        assert_eq!(hub.state(id).as_deref(), Some(state));
        assert_eq!(hub.state(TV).as_deref(), Some("off"));
    }
    assert_eq!(
        strip.commands(),
        [
            json!({ "v": true, "seg": [{ "id": 0, "pal": 2 }] }),
            json!({ "v": true, "seg": [{ "id": 0, "pal": 0 }] }),
            json!({ "v": true, "seg": [{ "id": 0, "sx": 7 }] }),
            json!({ "v": true, "seg": [{ "id": 0, "ix": 255 }] }),
        ]
    );
    let why = hub
        .refused("number.set_value", SPEED, json!({ "value": 256 }))
        .await?;
    assert!(why.contains("0 to 255"), "{why}");
    hub.stop().await
}

#[tokio::test]
async fn the_night_light_is_a_switch() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "switch.television_nightlight";
    hub.until_it_is(id, "off").await?;
    hub.call("switch.turn_on", id, json!({})).await?;
    assert_eq!(hub.state(id).as_deref(), Some("on"));
    hub.call("switch.toggle", id, json!({})).await?;
    assert_eq!(hub.state(id).as_deref(), Some("off"));
    let nightlight = |on: bool| json!({ "nl": { "on": on }, "v": true });
    assert_eq!(strip.commands(), [nightlight(true), nightlight(false)]);
    // Somebody starts it in the app, for a shorter time.
    strip.app(|model| {
        model.state["nl"] = json!({ "on": true, "dur": 20, "mode": 1, "tbri": 5, "rem": 1200 });
    });
    hub.until_it_is(id, "on").await?;
    assert_eq!(
        hub.attributes(id),
        json!({ "friendly_name": "Television Nightlight", "duration": 20, "target_brightness": 5 })
    );
    hub.stop().await
}

/// Whoever switches on everything in a room does not want its light to fade
/// away.
#[tokio::test]
async fn a_call_for_a_room_leaves_the_night_light_alone() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "on").await?;
    let room = hub.home.areas().create("Living room")?;
    let device = hub.home.devices().list().pop().ok_or("no device")?;
    hub.home.devices().set_area(&device.id, Some(&room.id))?;
    for whom in [
        json!({ "area_id": room.id }),
        json!({ "device_id": device.id }),
    ] {
        for service in ["homeassistant.turn_on", "switch.turn_on", "switch.toggle"] {
            call(hub.home.clone(), service.to_owned(), whom.clone()).await?;
        }
    }
    let on = json!({ "on": true, "v": true, "seg": [{ "id": 0, "on": true }] });
    assert_eq!(strip.commands(), [on.clone(), on]);
    hub.stop().await
}

/// In one message, so that nobody sees the new effect with the old palette.
#[tokio::test]
async fn an_effect_is_set_with_everything_it_is_made_of() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(TV, "on").await?;
    let data = json!({ "effect": "candle", "palette": "Sea", "speed": "7", "intensity": 8 });
    hub.call("wled.effect", TV, data).await?;
    assert_eq!(hub.attribute(TV, "effect"), json!("Candle"));
    assert_eq!(hub.state(PALETTE).as_deref(), Some("Sea"));
    hub.call("wled.effect", TV, json!({ "speed": 9 })).await?;
    assert_eq!(hub.state(SPEED).as_deref(), Some("9"));
    assert_eq!(
        strip.commands(),
        [
            json!({ "v": true, "seg": [{ "id": 0, "fx": 3, "pal": 1, "sx": 7, "ix": 8 }] }),
            json!({ "v": true, "seg": [{ "id": 0, "sx": 9 }] }),
        ]
    );
    hub.stop().await
}

/// As every service of the home: for all of them, for a room, for nobody.
#[tokio::test]
async fn an_effect_can_be_for_all_strips() -> TestResult {
    let (tv, cupboards) = (
        Strip::plug_in(television()).await?,
        Strip::plug_in(kitchen()).await?,
    );
    let hub = Hub::with(&[&tv, &cupboards])?;
    hub.until_it_is(TV, "on").await?;
    hub.until_it_is("light.kitchen_main", "on").await?;
    let blink = |whom: Value| {
        let mut data = whom;
        data["effect"] = json!("Blink");
        call(hub.home.clone(), "wled.effect".to_owned(), data)
    };
    blink(json!({ "entity_id": "none" })).await?;
    assert_eq!(tv.commands().len(), 0);
    let room = hub.home.areas().create("Kitchen")?;
    let devices = hub.home.devices().list().into_iter();
    let mut devices = devices.filter(|device| device.name.as_deref() == Some("Kitchen"));
    let device = devices.next().ok_or("no device")?;
    hub.home.devices().set_area(&device.id, Some(&room.id))?;
    blink(json!({ "area_id": room.id })).await?;
    for id in ["light.kitchen", "light.kitchen_sink"] {
        assert_eq!(hub.attribute(id, "effect"), json!("Blink"), "{id}");
    }
    assert_eq!(tv.commands().len(), 0);
    blink(json!({ "entity_id": "all" })).await?;
    assert_eq!(hub.attribute(TV, "effect"), json!("Blink"));
    hub.stop().await
}

#[tokio::test]
async fn what_a_strip_cannot_do_is_said_before_anything_is_done() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (shelf, main) = ("light.kitchen", "light.kitchen_main");
    hub.until_it_is(main, "on").await?;
    let palette = "select.kitchen_color_palette";
    for (service, id, data, expected) in [
        (
            "light.turn_on",
            shelf,
            json!({ "effect": "Rainbow road" }),
            "light.kitchen: it has no effect with the name `Rainbow road`",
        ),
        (
            "light.turn_on",
            shelf,
            json!({ "effect": "RSVD" }),
            "no effect",
        ),
        (
            "wled.effect",
            shelf,
            json!({ "effect": "RSVD" }),
            "no effect",
        ),
        (
            "wled.effect",
            shelf,
            json!({ "effect": "Blink", "palette": "Mud" }),
            "light.kitchen: it has no palette with the name `Mud`",
        ),
        // A look of its own has only a part.
        (
            "wled.effect",
            main,
            json!({ "effect": "Solid" }),
            "the device cannot do that",
        ),
        (
            "select.select_option",
            palette,
            json!({ "option": "Mud" }),
            "takes `Default`, `Sea`, `Woods`",
        ),
    ] {
        let why = hub.refused(service, id, data).await?;
        assert!(why.contains(expected) && why.contains(id), "{why}");
    }
    // One that could is not asked either.
    let both = "light.kitchen_sink, light.kitchen_main";
    hub.refused("wled.effect", both, json!({ "effect": "Blink" }))
        .await?;
    assert_eq!(strip.commands().len(), 0);
    // One that can is asked all the same, and one that is not there is left
    // out.
    let several = "light.kitchen_sink, light.attic";
    hub.call("wled.effect", several, json!({ "effect": "Blink" }))
        .await?;
    assert_eq!(
        hub.attribute("light.kitchen_sink", "effect"),
        json!("Blink")
    );
    // What the home knows that a light cannot do it does not ask for.
    hub.call("light.turn_on", main, json!({ "effect": "Blink" }))
        .await?;
    assert_eq!(strip.commands()[1], json!({ "on": true, "v": true }));
    hub.stop().await
}

#[tokio::test]
async fn an_effect_that_makes_no_sense_is_refused() -> TestResult {
    let hub = Hub::with(&[])?;
    for (data, expected) in [
        (
            json!({}),
            "needs an `effect`, a `palette`, a `speed` or an `intensity`",
        ),
        (json!({ "flash": "long" }), "does not take `flash`"),
        (json!({ "effect": ["Sea"] }), "takes a text for `effect`"),
        (json!({ "speed": 256 }), "takes 0 to 255 for `speed`"),
        (json!({ "speed": -1 }), "takes 0 to 255 for `speed`"),
        (
            json!({ "intensity": "much" }),
            "takes a whole number for `intensity`",
        ),
        (
            json!({ "intensity": null }),
            "takes a number for `intensity`",
        ),
    ] {
        let why = hub.refused("wled.effect", "light.x", data).await?;
        assert!(why.contains(&format!("wled.effect {expected}")), "{why}");
    }
    hub.stop().await
}

#[tokio::test]
async fn a_saved_look_is_chosen_by_its_name() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (presets, playlists) = ("select.kitchen_preset", "select.kitchen_playlist");
    let select = "select.select_option";
    hub.until_it_is(playlists, "unknown").await?;
    hub.call(select, presets, json!({ "option": "Dinner" }))
        .await?;
    assert_eq!(hub.state(presets).as_deref(), Some("Dinner"));
    assert_eq!(hub.attribute("light.kitchen_main", "brightness"), json!(30));
    hub.call(select, playlists, json!({ "option": "Party" }))
        .await?;
    assert_eq!(hub.state(playlists).as_deref(), Some("Party"));
    assert_eq!(
        strip.commands(),
        [json!({ "ps": 2, "v": true }), json!({ "ps": 3, "v": true })]
    );
    let choose = json!({ "option": "Party" });
    let why = hub.refused(select, presets, choose).await?;
    assert!(why.contains("takes `Cooking`, `Dinner`"), "{why}");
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
    let first = json!({ "entity_id": "number.kitchen_speed", "value": 1 });
    let second = json!({ "entity_id": "number.kitchen_sink_speed", "value": 2 });
    let service = || "number.set_value".to_owned();
    let first = tokio::spawn(call(hub.home.clone(), service(), first));
    strip.is_asked("POST /json/state", 1).await?;
    let second = tokio::spawn(call(hub.home.clone(), service(), second));
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    strip.app(|model| {
        if let Some(parts) = model.state["seg"].as_array_mut() {
            parts.pop();
        }
    });
    hub.until_it_is("number.kitchen_sink_speed", "unavailable")
        .await?;
    strip.answers_commands(true);
    first.await??;
    let why = second.await?.err().ok_or("it has worked")?.to_string();
    let expected = "number.kitchen_sink_speed: this part of the light strip is not there any more";
    assert!(why.contains(expected), "{why}");
    assert_eq!(strip.commands().len(), 1);
    hub.stop().await
}

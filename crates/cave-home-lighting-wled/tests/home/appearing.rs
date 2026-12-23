// SPDX-License-Identifier: Apache-2.0
//! What a strip is in the home.

use crate::strip::{Says, Strip, kitchen, part, television};
use crate::support::{Hub, TestResult, impatient, quick};
use cave_home_hub::State;
use cave_home_lighting_wled::Lang;
use cave_home_lighting_wled::home::Pace;
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn a_strip_with_one_part_is_one_light() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    assert_eq!(
        hub.shown(),
        [("light.television".to_owned(), "on".to_owned())]
    );
    assert_eq!(
        hub.attributes("light.television"),
        json!({
            "friendly_name": "Television",
            "supported_color_modes": ["rgb"], "color_mode": "rgb",
            "brightness": 128, "rgb_color": [255, 160, 0],
            "effect_list": ["Solid", "Blink", "Candle", "Sunrise"], "effect": "Solid",
            "palette_list": ["Default", "Sea", "Woods"], "palette": "Default",
            "speed": 100, "intensity": 50,
        })
    );
    let entity = hub
        .home
        .entities()
        .get("light.television")
        .ok_or("no entity")?;
    assert_eq!(
        (&*entity.platform, &*entity.unique_id),
        ("wled", "00005e005301_0")
    );
    let device = entity.device_id.and_then(|id| hub.home.devices().get(&id));
    let device = json!(device.ok_or("no device")?);
    assert_eq!(device["identifiers"], json!([["wled", "00005e005301"]]));
    assert_eq!(device["connections"], json!([["mac", "00:00:5e:00:53:01"]]));
    assert_eq!(device["name"], json!("Television"));
    assert_eq!(device["manufacturer"], json!("WLED"));
    assert_eq!(device["model"], json!("FOSS"));
    assert_eq!(device["sw_version"], json!("0.15.0"));
    assert_eq!(device["hw_version"], json!("esp32"));
    hub.stop().await
}

#[tokio::test]
async fn a_strip_with_several_parts_is_a_light_for_each_and_one_for_all() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    strip.with(|model| model.state["seg"][1]["bri"] = json!(40));
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_main", "on").await?;
    let on = |id: &str, state: &str| (id.to_owned(), state.to_owned());
    assert_eq!(
        hub.shown(),
        [
            on("light.kitchen", "on"),
            on("light.kitchen_main", "on"),
            on("light.kitchen_sink", "on"),
            on("select.kitchen_playlist", "unknown"),
            on("select.kitchen_preset", "unknown"),
        ]
    );
    assert_eq!(
        hub.attributes("light.kitchen_main"),
        json!({
            "friendly_name": "Kitchen Main", "supported_color_modes": ["brightness"],
            "color_mode": "brightness", "brightness": 128,
        })
    );
    // Each part has the brightness it has itself.
    assert_eq!(hub.attribute("light.kitchen", "brightness"), json!(255));
    assert_eq!(hub.attribute("light.kitchen_sink", "brightness"), json!(40));
    let ids: Vec<String> = hub
        .home
        .entities()
        .list()
        .into_iter()
        .map(|one| one.unique_id)
        .collect();
    assert_eq!(
        ids,
        [
            "00005e005302_0",
            "00005e005302",
            "00005e005302_1",
            "00005e005302_playlist",
            "00005e005302_preset"
        ]
    );
    assert_eq!(hub.home.devices().list().len(), 1);
    // As in Home Assistant each of them says what it is itself.
    strip.app(|model| model.state["on"] = json!(false));
    hub.until_it_is("light.kitchen_main", "off").await?;
    assert_eq!(hub.state("light.kitchen_sink").as_deref(), Some("on"));
    hub.stop().await
}

#[tokio::test]
async fn the_names_behind_that_of_the_strip_are_in_the_language_of_the_home() -> TestResult {
    for (language, main, preset, playlist) in [
        (Lang::De, "Haupt", "Voreinstellung", "Wiedergabeliste"),
        (Lang::Tr, "Ana", "Ön ayar", "Oynatma listesi"),
    ] {
        let mut model = kitchen();
        model.state["seg"][1]["n"] = Value::Null;
        let strip = Strip::plug_in(model).await?;
        let mut hub = Hub::empty()?;
        hub.look_after(&[&strip], quick(), language)?;
        hub.until("all five", |hub| hub.shown().len() == 5).await?;
        let states = hub.home.states().all(None);
        let mut names: Vec<String> = states.iter().map(State::name).collect();
        names.sort();
        let mut expected = vec![
            "Kitchen".to_owned(),
            "Kitchen Segment 1".to_owned(),
            format!("Kitchen {main}"),
            format!("Kitchen {preset}"),
            format!("Kitchen {playlist}"),
        ];
        expected.sort();
        assert_eq!(names, expected);
        hub.stop().await?;
    }
    Ok(())
}

/// The bits of the documentation, and what Home Assistant makes of them.
#[tokio::test]
async fn a_light_can_show_what_its_strip_can() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "light.television";
    let color = json!([10, 20, 30, 40]);
    let kinds: [(u8, Value, &str, Value, Value, Value); 8] = [
        (
            0,
            json!(["onoff"]),
            "onoff",
            Value::Null,
            Value::Null,
            Value::Null,
        ),
        (
            1,
            json!(["rgb"]),
            "rgb",
            json!([10, 20, 30]),
            Value::Null,
            Value::Null,
        ),
        (
            2,
            json!(["brightness"]),
            "brightness",
            Value::Null,
            Value::Null,
            Value::Null,
        ),
        (
            3,
            json!(["rgbw"]),
            "rgbw",
            json!([29, 34, 40]),
            color.clone(),
            Value::Null,
        ),
        (
            4,
            json!(["color_temp"]),
            "color_temp",
            Value::Null,
            Value::Null,
            json!(4258),
        ),
        (
            5,
            json!(["rgb"]),
            "rgb",
            json!([10, 20, 30]),
            Value::Null,
            Value::Null,
        ),
        (
            6,
            json!(["color_temp"]),
            "color_temp",
            Value::Null,
            Value::Null,
            json!(4258),
        ),
        (
            7,
            json!(["color_temp", "rgbw"]),
            "rgbw",
            json!([29, 34, 40]),
            color.clone(),
            Value::Null,
        ),
    ];
    for (bits, modes, mode, rgb, rgbw, white) in kinds {
        strip.app(|model| {
            model.info["leds"]["seglc"] = json!([bits]);
            model.state["seg"][0]["col"][0] = color.clone();
        });
        hub.until_it_has(id, "supported_color_modes", modes).await?;
        hub.until_it_has(id, "color_mode", json!(mode)).await?;
        hub.until_it_has(id, "rgb_color", rgb).await?;
        assert_eq!(hub.attribute(id, "rgbw_color"), rgbw, "{bits}");
        assert_eq!(hub.attribute(id, "color_temp_kelvin"), white, "{bits}");
        let has_limits = hub.attribute(id, "min_color_temp_kelvin") == json!(2000)
            && hub.attribute(id, "max_color_temp_kelvin") == json!(6535);
        assert_eq!(has_limits, bits & 4 != 0 && bits != 5, "{bits}");
        assert_eq!(
            hub.attribute(id, "brightness").is_null(),
            bits == 0,
            "{bits}"
        );
    }
    // Without red, green and blue it shows its white.
    strip.app(|model| model.state["seg"][0]["col"][0] = json!([0, 0, 0, 255]));
    hub.until_it_has(id, "color_mode", json!("color_temp"))
        .await?;
    assert_eq!(hub.attribute(id, "color_temp_kelvin"), json!(4258));
    assert_eq!(hub.attribute(id, "rgbw_color"), Value::Null);
    hub.stop().await
}

/// As in Home Assistant: the choices stay, the values are not known.
#[tokio::test]
async fn a_light_that_is_off_has_no_values() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    strip.with(|model| model.state["on"] = json!(false));
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "off").await?;
    let id = "light.television";
    for name in [
        "brightness",
        "color_mode",
        "rgb_color",
        "effect",
        "palette",
        "speed",
        "intensity",
    ] {
        let attributes = hub.attributes(id);
        assert!(attributes.get(name).is_some_and(Value::is_null), "{name}");
    }
    assert_eq!(
        hub.attribute(id, "effect_list").as_array().map(Vec::len),
        Some(4)
    );
    // The only part is off when it is off itself, too.
    strip.app(|model| {
        model.state["on"] = json!(true);
        model.state["seg"][0]["on"] = json!(false);
        model.state["seg"][0]["n"] = json!("Shelf");
    });
    strip.app(|model| model.effects = json!(["Solid"]));
    strip.app(|model| model.info["fxcount"] = json!(1));
    hub.until_it_has(id, "effect_list", json!(["Solid"]))
        .await?;
    assert_eq!(hub.state(id).as_deref(), Some("off"));
    // It is the whole strip, and is called like that.
    assert_eq!(hub.attribute(id, "friendly_name"), json!("Television"));
    hub.stop().await
}

#[tokio::test]
async fn the_brightness_of_the_only_part_is_that_of_both_together() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "light.television";
    for (whole, part, both) in [(255, 255, 255), (100, 128, 50), (1, 1, 1)] {
        strip.app(|model| {
            model.state["bri"] = json!(whole);
            model.state["seg"][0]["bri"] = json!(part);
        });
        hub.until_it_has(id, "brightness", json!(both)).await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn a_part_that_comes_is_added_and_one_that_goes_keeps_its_name() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    strip.app(|model| model.state["seg"] = json!([part(0, 0, 30), part(4, 30, 60)]));
    hub.until_it_is("light.television_segment_4", "on").await?;
    hub.until_it_is("light.television_main", "on").await?;
    assert_eq!(hub.state("light.television").as_deref(), Some("on"));
    hub.home
        .entities()
        .rename("light.television_segment_4", Some("Shelf"))?;
    strip.app(|model| model.state["seg"] = json!([part(0, 0, 60)]));
    hub.until_it_is("light.television_segment_4", "unavailable")
        .await?;
    hub.until_it_is("light.television_main", "unavailable")
        .await?;
    assert_eq!(hub.state("light.television").as_deref(), Some("on"));
    strip.app(|model| model.state["seg"] = json!([part(0, 0, 30), part(4, 30, 60)]));
    hub.until_it_is("light.television_segment_4", "on").await?;
    let name = hub.attribute("light.television_segment_4", "friendly_name");
    assert_eq!(name, json!("Shelf"));
    hub.stop().await
}

/// A strip without any part has nothing that shines, and that is no light for
/// the whole of it either.
#[tokio::test]
async fn a_strip_without_parts_is_no_light() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    strip.app(|model| model.state["seg"] = json!([]));
    hub.until_it_is("light.television", "unavailable").await?;
    assert_eq!(hub.shown().len(), 1);
    strip.app(|model| model.state["seg"] = json!([part(0, 0, 60)]));
    hub.until_it_is("light.television", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_strip_that_is_renamed_keeps_its_ids() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_main", "on").await?;
    strip.app(|model| model.info["name"] = json!("Cupboards"));
    let named = json!("Cupboards Main");
    hub.until_it_has("light.kitchen_main", "friendly_name", named)
        .await?;
    let sink = json!("Cupboards Sink");
    hub.until_it_has("light.kitchen_sink", "friendly_name", sink)
        .await?;
    // The part gets another name in the app.
    strip.app(|model| model.state["seg"][1]["n"] = json!("Stove"));
    let stove = json!("Cupboards Stove");
    hub.until_it_has("light.kitchen_sink", "friendly_name", stove)
        .await?;
    assert_eq!(hub.shown().len(), 5);
    let device = hub.home.devices().list().pop().ok_or("no device")?;
    assert_eq!(json!(device)["name"], json!("Cupboards"));
    hub.stop().await
}

/// The strip has other software now, with other effects.
#[tokio::test]
async fn a_strip_that_is_updated_is_asked_again_what_it_can_do() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "light.television";
    hub.until_it_is(id, "on").await?;
    strip.app(|model| {
        model.info["ver"] = json!("16.0.0");
        model.effects = json!(["Solid", "Waves"]);
        model.palettes = json!(["Default", "Desert"]);
    });
    hub.until_it_has(id, "effect_list", json!(["Solid", "Waves"]))
        .await?;
    hub.until_it_has(id, "palette_list", json!(["Default", "Desert"]))
        .await?;
    let device = hub.home.devices().list().pop().ok_or("no device")?;
    assert_eq!(json!(device)["sw_version"], json!("16.0.0"));
    // It was not asked for anything twice that has not changed.
    assert_eq!(strip.times("GET /presets.json"), 1);
    hub.stop().await
}

#[tokio::test]
async fn the_home_knows_its_strips_after_a_restart() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    hub.home
        .entities()
        .rename("light.kitchen_sink", Some("Dishes"))?;
    strip.app(|model| model.info["name"] = json!("Cupboards"));
    let mut hub = hub.restart().await?;
    assert_eq!(
        hub.state("light.kitchen_sink").as_deref(),
        Some("unavailable")
    );
    hub.look_after(&[&strip], quick(), Lang::En)?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    assert_eq!(
        hub.attribute("light.kitchen_sink", "friendly_name"),
        json!("Dishes")
    );
    hub.until_it_is("light.kitchen_main", "on").await?;
    assert_eq!(hub.shown().len(), 5);
    hub.stop().await
}

/// A strip that does not tell its effects is a light all the same.
#[tokio::test]
async fn a_strip_that_does_not_tell_everything_is_in_the_home() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let id = "light.television";
    strip.says("/json/eff", Says::Text(503, r#"{"error":3}"#.to_owned()));
    strip.says("/json/pal", Says::Text(200, "x".repeat(70_000)));
    strip.says("/presets.json", Says::Text(200, "[1, 2".to_owned()));
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(id, "on").await?;
    assert_eq!(hub.attribute(id, "effect_list"), json!([]));
    assert_eq!(hub.attribute(id, "effect"), Value::Null);
    assert_eq!(hub.attribute(id, "palette_list"), json!([]));
    // It is asked again until it does.
    strip.with(|model| model.presets = json!({ "1": { "n": "Film" } }));
    strip.is_well();
    hub.until_it_has(id, "effect", json!("Solid")).await?;
    hub.until_it_has(id, "palette", json!("Default")).await?;
    hub.until_it_has("select.television_preset", "options", json!(["Film"]))
        .await?;
    hub.stop().await
}

/// Two lists that never come are asked for once each before the light is there.
#[tokio::test]
async fn a_strip_is_there_as_soon_as_it_was_asked_for_everything_once() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    for path in ["/json/eff", "/json/pal"] {
        strip.says(path, Says::Nothing);
    }
    strip.with(|model| model.presets = json!({ "1": { "n": "Film" } }));
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is("light.television", "on").await?;
    assert_eq!(strip.times("GET /json/eff"), 1);
    assert_eq!(strip.times("GET /json/pal"), 1);
    assert_eq!(
        hub.state("select.television_preset").as_deref(),
        Some("unknown")
    );
    hub.stop().await
}

/// The file with the presets is large for a small computer.
#[tokio::test]
async fn the_file_with_the_presets_has_more_time() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    strip.with(|model| model.presets = json!({ "1": { "n": "Film" } }));
    strip.says("/presets.json", Says::Late(Duration::from_secs(3)));
    let pace = Pace {
        answer: Duration::from_secs(2),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    let options = json!(["Film"]);
    hub.until_it_has("select.television_preset", "options", options)
        .await?;
    assert_eq!(strip.times("GET /presets.json"), 1);
    hub.stop().await
}

#[tokio::test]
async fn saved_looks_are_a_choice() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let (presets, playlists) = ("select.kitchen_preset", "select.kitchen_playlist");
    hub.until_it_is(presets, "unknown").await?;
    assert_eq!(
        hub.attribute(presets, "options"),
        json!(["Cooking", "Dinner"])
    );
    assert_eq!(hub.attribute(playlists, "options"), json!(["Party"]));
    strip.app(|model| model.state["ps"] = json!(2));
    hub.until_it_is(presets, "Dinner").await?;
    strip.app(|model| model.state["pl"] = json!(3));
    hub.until_it_is(playlists, "Party").await?;
    // The household saves another one, and removes the list.
    strip.app(|model| {
        model.presets = json!({ "2": { "n": "Supper" }, "5": { "n": "Breakfast" } });
        model.info["fs"]["pmt"] = json!(2);
    });
    hub.until_it_has(presets, "options", json!(["Breakfast", "Supper"]))
        .await?;
    assert_eq!(hub.state(presets).as_deref(), Some("Supper"));
    hub.until_it_is(playlists, "unavailable").await?;
    hub.stop().await
}

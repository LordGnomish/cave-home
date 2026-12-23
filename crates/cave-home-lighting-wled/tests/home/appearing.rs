// SPDX-License-Identifier: Apache-2.0
//! What a strip is in the home.

use crate::strip::{Says, Strip, kitchen, part, television, wired_with};
use crate::support::{Hub, NEVER, TestResult, impatient, quick};
use cave_home_hub::State;
use cave_home_lighting_wled::Lang;
use cave_home_lighting_wled::home::Pace;
use serde_json::{Value, json};
use std::time::Duration;

/// Entities and their states, as the home lists them.
fn states(states: &[(&str, &str)]) -> Vec<(String, String)> {
    let states = states.iter();
    states
        .map(|(id, state)| ((*id).to_owned(), (*state).to_owned()))
        .collect()
}

#[tokio::test]
async fn a_strip_with_one_part_is_one_light() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    assert_eq!(
        hub.shown(),
        states(&[
            ("light.television", "on"),
            ("number.television_intensity", "50"),
            ("number.television_speed", "100"),
            ("select.television_color_palette", "Default"),
            ("switch.television_nightlight", "off"),
        ])
    );
    // Effects (4) and transitions (32).
    assert_eq!(
        hub.attributes("light.television"),
        json!({
            "friendly_name": "Television", "supported_features": 36,
            "supported_color_modes": ["rgb"], "color_mode": "rgb", "brightness": 128,
            "rgb_color": [255, 160, 0], "hs_color": [37.647, 100.0], "xy_color": [0.569, 0.411],
            "effect_list": ["Solid", "Blink", "Candle", "Sunrise"], "effect": "Solid",
        })
    );
    assert_eq!(
        hub.attributes("select.television_color_palette"),
        json!({
            "friendly_name": "Television Color palette", "options": ["Default", "Sea", "Woods"],
        })
    );
    for (id, name) in [
        ("number.television_speed", "Television Speed"),
        ("number.television_intensity", "Television Intensity"),
    ] {
        let expected =
            json!({ "friendly_name": name, "min": 0, "max": 255, "step": 1, "mode": "auto" });
        assert_eq!(hub.attributes(id), expected);
    }
    assert_eq!(
        hub.attributes("switch.television_nightlight"),
        json!({ "friendly_name": "Television Nightlight", "duration": 60, "target_brightness": 0 })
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
    assert_eq!(
        hub.shown(),
        states(&[
            ("light.kitchen", "on"),
            ("light.kitchen_main", "on"),
            ("light.kitchen_sink", "on"),
            ("number.kitchen_intensity", "50"),
            ("number.kitchen_sink_intensity", "50"),
            ("number.kitchen_sink_speed", "100"),
            ("number.kitchen_speed", "100"),
            ("select.kitchen_color_palette", "Default"),
            ("select.kitchen_playlist", "unknown"),
            ("select.kitchen_preset", "unknown"),
            ("select.kitchen_sink_color_palette", "Default"),
            ("switch.kitchen_nightlight", "off"),
        ])
    );
    assert_eq!(
        hub.attributes("light.kitchen_main"),
        json!({
            "friendly_name": "Kitchen Main", "supported_features": 32,
            "supported_color_modes": ["brightness"], "color_mode": "brightness",
            "brightness": 128, "group_entities": ["light.kitchen", "light.kitchen_sink"],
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
            "00005e005302_intensity_0",
            "00005e005302_intensity_1",
            "00005e005302_speed_1",
            "00005e005302_speed_0",
            "00005e005302_palette_0",
            "00005e005302_playlist",
            "00005e005302_preset",
            "00005e005302_palette_1",
            "00005e005302_nightlight",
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
    let german = [
        "Haupt",
        "Voreinstellung",
        "Wiedergabeliste",
        "Nachtlicht",
        "Farbpalette",
        "Geschwindigkeit",
        "Intensität",
        "Segment 1 Farbpalette",
        "Segment 1 Geschwindigkeit",
        "Segment 1 Intensität",
    ];
    let turkish = [
        "Ana",
        "Ön ayar",
        "Oynatma listesi",
        "Gece lambası",
        "Renk paleti",
        "Hız",
        "Yoğunluk",
        "Segment 1 renk paleti",
        "Segment 1 hızı",
        "Segment 1 yoğunluğu",
    ];
    for (language, words) in [(Lang::De, german), (Lang::Tr, turkish)] {
        let mut model = kitchen();
        model.state["seg"][1]["n"] = Value::Null;
        let strip = Strip::plug_in(model).await?;
        let mut hub = Hub::empty()?;
        hub.look_after(&[&strip], quick(), language)?;
        hub.until("all twelve", |hub| hub.shown().len() == 12)
            .await?;
        let states = hub.home.states().all(None);
        let mut names: Vec<String> = states.iter().map(State::name).collect();
        names.sort();
        let mut expected = vec!["Kitchen".to_owned(), "Kitchen Segment 1".to_owned()];
        expected.extend(words.map(|word| format!("Kitchen {word}")));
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
            json!([255, 212, 178]),
            Value::Null,
            json!(4258),
        ),
        (
            5,
            json!(["color_temp", "rgb"]),
            "rgb",
            json!([10, 20, 30]),
            Value::Null,
            Value::Null,
        ),
        (
            6,
            json!(["color_temp"]),
            "color_temp",
            json!([255, 212, 178]),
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
        assert_eq!(has_limits, bits & 4 != 0, "{bits}");
        // What has no color and no white from warm to cold has nothing to say
        // about that.
        let attributes = hub.attributes(id);
        for name in ["hs_color", "rgb_color", "xy_color"] {
            let has_it = attributes.get(name).is_some();
            assert_eq!(has_it, ![0, 2].contains(&bits), "{bits}: {name}");
        }
        assert_eq!(
            hub.attribute(id, "brightness").is_null(),
            bits == 0,
            "{bits}"
        );
        // How its lights are connected makes a difference for the last one only.
        let asked = strip.times("GET /json/cfg");
        assert_eq!(asked, usize::from(bits == 7), "{bits}");
    }
    hub.stop().await
}

/// It shows a white from warm to cold when all of its white is on and nothing
/// else. Less of it is a color.
#[tokio::test]
async fn a_light_that_shows_all_of_its_white_says_how_warm_it_is() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "light.television";
    for (bits, color, mode, rgb) in [
        (7, [0, 0, 0, 255], "color_temp", [255, 212, 178]),
        (7, [0, 0, 0, 128], "rgbw", [128, 128, 128]),
        (7, [255, 255, 255, 255], "rgbw", [255, 255, 255]),
        (5, [255, 255, 255, 9], "color_temp", [255, 212, 178]),
        (5, [0, 0, 0, 255], "rgb", [0, 0, 0]),
    ] {
        strip.app(|model| {
            model.info["leds"]["seglc"] = json!([bits]);
            model.state["seg"][0]["col"][0] = json!(color);
        });
        hub.until(&format!("{bits}, {color:?}"), |hub| {
            hub.attribute(id, "color_mode") == json!(mode)
                && hub.attribute(id, "rgb_color") == json!(rgb)
        })
        .await?;
        let is_white = mode == "color_temp";
        let kelvin = hub.attribute(id, "color_temp_kelvin");
        assert_eq!(kelvin, json!(is_white.then_some(4258)), "{color:?}");
        let shown = json!((mode == "rgbw").then_some(color));
        assert_eq!(hub.attribute(id, "rgbw_color"), shown, "{color:?}");
    }
    hub.stop().await
}

/// Where every light has a warm and a cold white of its own, the home can mix
/// them. The strip is asked for its configuration for that, and only then.
#[tokio::test]
async fn a_strip_with_two_whites_shows_both() -> TestResult {
    let mut model = television();
    model.info["leds"]["seglc"] = json!([7]);
    model.state["seg"][0]["col"][0] = json!([10, 20, 30, 40]);
    model.config["hw"]["led"] = wired_with(28);
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "light.television";
    hub.until_it_is(id, "on").await?;
    let attributes = hub.attributes(id);
    let shown = |name: &str| attributes.get(name).cloned();
    assert_eq!(
        shown("supported_color_modes"),
        Some(json!(["color_temp", "rgbww"]))
    );
    assert_eq!(shown("color_mode"), Some(json!("rgbww")));
    assert_eq!(shown("rgbww_color"), Some(json!([10, 20, 30, 19, 20])));
    assert_eq!(shown("rgb_color"), Some(json!([23, 26, 30])));
    assert_eq!(shown("hs_color"), Some(json!([214.286, 23.333])));
    assert_eq!(shown("xy_color"), Some(json!([0.285, 0.303])));
    assert_eq!(shown("color_temp_kelvin"), Some(Value::Null));
    assert_eq!(shown("rgbw_color"), None);
    // Somebody has it wired in another way. Now both are as bright as they can be
    // in the middle.
    strip.app(|model| {
        model.config["hw"]["led"]["cb"] = json!(100);
        model.info["leds"]["lc"] = json!(7);
    });
    hub.until_it_has(id, "rgbww_color", json!([10, 20, 30, 39, 40]))
        .await?;
    assert_eq!(strip.times("GET /json/cfg"), 2);
    let data = json!({ "rgbww_color": [1, 2, 3, 50, 100] });
    hub.call("light.turn_on", id, data).await?;
    let told = strip.commands().pop().ok_or("nothing")?;
    assert_eq!(told["seg"][0]["col"], json!([[1, 2, 3, 100]]));
    assert_eq!(told["seg"][0]["cct"], json!(65));
    // All of its white is a white from warm to cold here, too.
    strip.app(|model| model.state["seg"][0]["col"][0] = json!([0, 0, 0, 255]));
    hub.until_it_has(id, "color_mode", json!("color_temp"))
        .await?;
    assert_eq!(hub.attribute(id, "rgbww_color"), Value::Null);
    hub.stop().await
}

/// It says nothing about its lights. That is no reason for it not to be there.
#[tokio::test]
async fn a_strip_that_keeps_its_configuration_to_itself_is_there() -> TestResult {
    let mut model = television();
    model.info["leds"]["seglc"] = json!([7]);
    let strip = Strip::plug_in(model).await?;
    strip.says("/json/cfg", Says::Text(404, "no such page".to_owned()));
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    assert_eq!(
        hub.attribute("light.television", "supported_color_modes"),
        json!(["color_temp", "rgbw"])
    );
    hub.stop().await
}

/// Without a word from the strip in between.
#[tokio::test]
async fn a_strip_without_time_for_its_configuration_is_asked_again() -> TestResult {
    let mut model = television();
    model.info["leds"]["seglc"] = json!([7]);
    model.config["hw"]["led"] = wired_with(28);
    let strip = Strip::plug_in(model).await?;
    strip.says_once("/json/cfg", Says::Text(503, String::new()));
    let pace = Pace {
        poll: NEVER,
        heartbeat: NEVER,
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    let both = json!(["color_temp", "rgbww"]);
    hub.until_it_has("light.television", "supported_color_modes", both)
        .await?;
    assert_eq!(strip.times("GET /json/cfg"), 2);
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
        "hs_color",
        "xy_color",
        "effect",
    ] {
        let attributes = hub.attributes(id);
        assert!(attributes.get(name).is_some_and(Value::is_null), "{name}");
    }
    assert_eq!(
        hub.attribute(id, "effect_list").as_array().map(Vec::len),
        Some(4)
    );
    // Those that are no light still say how it will be.
    assert_eq!(hub.state("number.television_speed").as_deref(), Some("100"));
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
    let speed = "number.television_segment_4_speed";
    assert_eq!(hub.state(speed).as_deref(), Some("100"));
    hub.home
        .entities()
        .rename("light.television_segment_4", Some("Shelf"))?;
    strip.app(|model| model.state["seg"] = json!([part(0, 0, 60)]));
    hub.until_it_is("light.television_segment_4", "unavailable")
        .await?;
    hub.until_it_is("light.television_main", "unavailable")
        .await?;
    assert_eq!(hub.state(speed).as_deref(), Some("unavailable"));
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
    assert_eq!(hub.state("light.television_main"), None);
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
    let speed = hub.attribute("number.kitchen_sink_speed", "friendly_name");
    assert_eq!(speed, json!("Cupboards Stove speed"));
    assert_eq!(hub.shown().len(), 12);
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
    let palettes = json!(["Default", "Desert"]);
    hub.until_it_has("select.television_color_palette", "options", palettes)
        .await?;
    let device = hub.home.devices().list().pop().ok_or("no device")?;
    assert_eq!(json!(device)["sw_version"], json!("16.0.0"));
    // It was not asked for anything twice that has not changed.
    assert_eq!(strip.times("GET /presets.json"), 1);
    hub.stop().await
}

/// Somebody has taken it out in the app. It is unavailable, and no light of the
/// strip any more.
#[tokio::test]
async fn the_light_for_the_whole_strip_names_the_parts_that_there_are() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    strip.with(|model| {
        model.state["seg"] = json!([part(0, 0, 20), part(2, 20, 40), part(4, 40, 60)]);
    });
    let hub = Hub::with(&[&strip])?;
    let id = "light.television_main";
    let parts = [
        "light.television",
        "light.television_segment_2",
        "light.television_segment_4",
    ];
    hub.until_it_has(id, "group_entities", json!(parts)).await?;
    strip.app(|model| model.state["seg"] = json!([part(0, 0, 40), part(4, 40, 60)]));
    hub.until_it_is(parts[1], "unavailable").await?;
    hub.until_it_has(id, "group_entities", json!([parts[0], parts[2]]))
        .await?;
    hub.stop().await
}

/// It was away for a moment, or somebody has put other files on it. The date of
/// its presets is the same: it does not know the time.
#[tokio::test]
async fn a_strip_that_has_started_again_is_asked_for_everything() -> TestResult {
    let mut model = television();
    model.info["uptime"] = json!(5000);
    model.info["leds"]["seglc"] = json!([7]);
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    let id = "light.television";
    hub.until_it_is(id, "on").await?;
    strip.app(|model| {
        model.info["uptime"] = json!(5001);
        model.state["bri"] = json!(20);
    });
    hub.until_it_has(id, "brightness", json!(20)).await?;
    let lists = ["/json/eff", "/json/pal", "/presets.json", "/json/cfg"];
    let lists = lists.map(|page| format!("GET {page}"));
    assert_eq!(lists.clone().map(|list| strip.times(&list)), [1; 4]);
    strip.app(|model| {
        model.info["uptime"] = json!(3);
        model.presets = json!({ "1": { "n": "Film" } });
    });
    hub.until_it_is("select.television_preset", "unknown")
        .await?;
    for list in &lists {
        strip.is_asked(list, 2).await?;
    }
    assert_eq!(lists.map(|list| strip.times(&list)), [2; 4]);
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
    assert_eq!(hub.shown().len(), 12);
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
    let before = strip.with(|model| model.state["nl"].take());
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(id, "on").await?;
    assert_eq!(hub.attribute(id, "effect_list"), json!([]));
    assert_eq!(hub.attribute(id, "effect"), Value::Null);
    let palette = "select.television_color_palette";
    let night_light = "switch.television_nightlight";
    assert_eq!((hub.state(palette), hub.state(night_light)), (None, None));
    // It is asked again until it does.
    strip.with(|model| model.presets = json!({ "1": { "n": "Film" } }));
    strip.is_well();
    strip.app(|model| model.state["nl"] = before);
    hub.until_it_has(id, "effect", json!("Solid")).await?;
    hub.until_it_is(palette, "Default").await?;
    hub.until_it_is(night_light, "off").await?;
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
    let lists = ["GET /json/eff", "GET /json/pal", "GET /presets.json"];
    let mut asked = strip.asked();
    asked.retain(|what| lists.contains(&what.as_str()));
    asked.truncate(lists.len());
    assert_eq!(asked, lists);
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

/// Somebody makes a palette in the app, and uses it.
#[tokio::test]
async fn a_palette_that_somebody_has_made_is_a_choice() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let palette = "select.television_color_palette";
    hub.until_it_is(palette, "Default").await?;
    strip.app(|model| {
        model.info["palcount"] = json!(4);
        model.info["cpalcount"] = json!(1);
        model.state["seg"][0]["pal"] = json!(255);
    });
    hub.until_it_is(palette, "Custom 1").await?;
    assert_eq!(
        hub.attribute(palette, "options"),
        json!(["Custom 1", "Default", "Sea", "Woods"])
    );
    let choose = json!({ "option": "Custom 1" });
    hub.call("select.select_option", palette, choose).await?;
    assert_eq!(strip.commands()[0]["seg"][0]["pal"], json!(255));
    hub.stop().await
}

/// A small device has no palettes, and says so with nothing at all.
#[tokio::test]
async fn a_strip_without_palettes_has_no_choice_of_them() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    strip.with(|model| model.palettes = Value::Null);
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    assert_eq!(hub.state("select.television_color_palette"), None);
    // It is asked for them once.
    strip.app(|model| model.effects = json!(["Solid"]));
    strip.app(|model| model.info["fxcount"] = json!(1));
    hub.until_it_has("light.television", "effect_list", json!(["Solid"]))
        .await?;
    assert_eq!(strip.times("GET /json/pal"), 1);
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

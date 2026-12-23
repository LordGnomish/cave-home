// SPDX-License-Identifier: Apache-2.0
//! The five kinds of light, with the attributes Home Assistant has for them
//! (`components/light/__init__.py`, release 2026.5.2).

use crate::device::{Device, Plugged, lamp, light};
use crate::support::{Hub, Scratch, TestError, TestResult};
use serde_json::{Value, json};

const LAMP: &str = "light.reading_lamp";

/// A home with a lamp that has a light with these `values` and is on.
async fn home_with(scratch: &Scratch, values: &Value) -> Result<(Hub, Plugged), TestError> {
    let hub = Hub::start(scratch).await?;
    let lamp = Device {
        outputs: vec![true],
        ..light(values)
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is(LAMP, "on").await?;
    Ok((hub, lamp))
}

#[tokio::test]
async fn each_kind_of_light_has_the_attributes_home_assistant_gives_it() -> TestResult {
    for (values, on, off) in [
        (
            json!({ "Dimmer": 40 }),
            json!({
                "supported_color_modes": ["brightness"],
                "color_mode": "brightness", "brightness": 102,
            }),
            json!({
                "supported_color_modes": ["brightness"],
                "color_mode": null, "brightness": null,
            }),
        ),
        (
            json!({ "Dimmer": 100, "Color": "8080", "CT": 300 }),
            json!({
                "supported_color_modes": ["color_temp"],
                "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6535,
                "color_mode": "color_temp", "brightness": 255, "color_temp_kelvin": 3333,
            }),
            json!({
                "supported_color_modes": ["color_temp"],
                "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6535,
                "color_mode": null, "brightness": null, "color_temp_kelvin": null,
            }),
        ),
        (
            json!({ "Dimmer": 60, "Color": "004C99", "HSBColor": "210,100,60" }),
            json!({
                "supported_color_modes": ["hs"],
                "color_mode": "hs", "brightness": 153, "hs_color": [210.0, 100.0],
            }),
            json!({
                "supported_color_modes": ["hs"],
                "color_mode": null, "brightness": null, "hs_color": null,
            }),
        ),
        (
            // It shows white.
            json!({ "Dimmer": 60, "Color": "00000099", "HSBColor": "0,0,0", "White": 60 }),
            json!({
                "supported_color_modes": ["hs", "white"],
                "color_mode": "white", "brightness": 153, "hs_color": null,
            }),
            json!({
                "supported_color_modes": ["hs", "white"],
                "color_mode": null, "brightness": null, "hs_color": null,
            }),
        ),
        (
            // It shows a color.
            json!({
                "Dimmer": 60, "Color": "004C990000", "HSBColor": "210,100,60",
                "White": 0, "CT": 153,
            }),
            json!({
                "supported_color_modes": ["color_temp", "hs"],
                "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6535,
                "color_mode": "hs", "brightness": 153, "hs_color": [210.0, 100.0],
                "color_temp_kelvin": null,
            }),
            json!({
                "supported_color_modes": ["color_temp", "hs"],
                "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6535,
                "color_mode": null, "brightness": null, "hs_color": null,
                "color_temp_kelvin": null,
            }),
        ),
    ] {
        let scratch = Scratch::new()?;
        let (hub, lamp) = home_with(&scratch, &values).await?;
        hub.until("its values", |hub| hub.attributes(LAMP) == on)
            .await
            .map_err(|error| format!("{error}: {}", hub.attributes(LAMP)))?;
        lamp.press(0)?;
        hub.until_it_is(LAMP, "off").await?;
        assert_eq!(hub.attributes(LAMP), off, "{values}");
        hub.stop().await?;
    }
    Ok(())
}

/// White and color of one light: only what it shows is said about it.
#[tokio::test]
async fn a_light_with_colors_changes_over_to_white_and_back() -> TestResult {
    let scratch = Scratch::new()?;
    let colored = json!({
        "Dimmer": 60, "Color": "004C990000", "HSBColor": "210,100,60", "White": 0, "CT": 250,
    });
    let (hub, lamp) = home_with(&scratch, &colored).await?;
    let mode = |hub: &Hub| hub.attributes(LAMP)["color_mode"].clone();
    hub.until("a color", |hub| mode(hub) == json!("hs")).await?;
    let white = json!({
        "POWER": "ON", "Dimmer": 60, "Color": "0000009999", "HSBColor": "0,0,0",
        "White": 60, "CT": 250,
    });
    lamp.says("stat/lamp/RESULT", &white.to_string())?;
    hub.until("white", |hub| mode(hub) == json!("color_temp"))
        .await?;
    let attributes = hub.attributes(LAMP);
    assert_eq!(attributes["color_temp_kelvin"], json!(4000));
    assert_eq!(attributes["hs_color"], Value::Null);
    let mut colored = colored;
    colored["POWER"] = json!("ON");
    lamp.says("stat/lamp/RESULT", &colored.to_string())?;
    hub.until("a color again", |hub| mode(hub) == json!("hs"))
        .await?;
    assert_eq!(hub.attributes(LAMP)["hs_color"], json!([210.0, 100.0]));
    hub.stop().await
}

#[tokio::test]
async fn a_light_is_told_the_color_or_the_white_it_has() -> TestResult {
    // What it is like, what somebody wants, and what it is told before it is
    // told to go on.
    for (values, wanted) in [
        (
            json!({ "Dimmer": 80, "Color": "6666", "CT": 300 }),
            // In mireds, and no warmer or colder than there is.
            &[
                (json!({ "color_temp_kelvin": 4000 }), &[("CT", "250")][..]),
                (
                    json!({ "color_temp_kelvin": 1000, "brightness_pct": 30 }),
                    &[("Dimmer", "30"), ("CT", "500")],
                ),
                (json!({ "color_temp_kelvin": 10000 }), &[("CT", "153")]),
            ][..],
        ),
        (
            json!({ "Dimmer": 60, "Color": "004C99", "HSBColor": "210,100,60" }),
            // How bright it is, is said with the color. It stays as it is if
            // nobody wants it otherwise.
            &[
                (
                    json!({ "hs_color": [359.6, 49.5] }),
                    &[("HSBColor", "360,50,60")],
                ),
                (
                    json!({ "color_name": "blue", "brightness_pct": 30 }),
                    &[("HSBColor", "240,100,30")],
                ),
            ],
        ),
        (
            json!({ "Dimmer": 60, "Color": "00000099", "HSBColor": "0,0,0", "White": 60 }),
            &[
                (json!({ "white": true }), &[("White", "60")]),
                (json!({ "white": 128 }), &[("White", "50")]),
                (
                    json!({ "rgb_color": [255, 0, 0] }),
                    &[("HSBColor", "0,100,60")],
                ),
            ],
        ),
        (
            json!({
                "Dimmer": 60, "Color": "004C990000", "HSBColor": "210,100,60",
                "White": 0, "CT": 153,
            }),
            &[
                (json!({ "color_temp_kelvin": 4000 }), &[("CT", "250")]),
                (
                    json!({ "xy_color": [0.701, 0.299] }),
                    &[("HSBColor", "0,100,60")],
                ),
            ],
        ),
        (
            json!({ "Dimmer": 60 }),
            &[(json!({ "color_name": "blue" }), &[])],
        ),
    ] {
        let scratch = Scratch::new()?;
        let (hub, mut lamp) = home_with(&scratch, &values).await?;
        for (data, told) in wanted {
            hub.call("light.turn_on", LAMP, data.clone()).await?;
            for (name, payload) in *told {
                let command = lamp.command().await?;
                assert_eq!(command.topic, format!("cmnd/lamp/{name}"), "{data}");
                assert_eq!(command.payload, *payload, "{data}");
            }
            let command = lamp.command().await?;
            assert_eq!(command.topic, "cmnd/lamp/POWER1", "{data}");
            assert_eq!(command.payload, "1", "{data}");
        }
        hub.stop().await?;
    }
    Ok(())
}

/// It says a word that nobody understands, so nobody knows whether it is on. It
/// is a lamp with colors all the same, and somebody wants it red.
#[tokio::test]
async fn a_light_with_a_strange_word_still_has_its_colors() -> TestResult {
    let scratch = Scratch::new()?;
    let values = json!({ "Dimmer": 60, "Color": "004C99", "HSBColor": "210,100,60" });
    let (hub, mut lamp) = home_with(&scratch, &values).await?;
    lamp.says("stat/lamp/POWER", "HOLD")?;
    hub.until_it_is(LAMP, "unknown").await?;
    let looks = json!({
        "supported_color_modes": ["hs"],
        "color_mode": null, "brightness": null, "hs_color": null,
    });
    assert_eq!(hub.attributes(LAMP), looks);
    hub.call("light.turn_on", LAMP, json!({ "color_name": "red" }))
        .await?;
    let command = lamp.command().await?;
    assert_eq!(command.topic, "cmnd/lamp/HSBColor");
    assert_eq!(command.payload, "0,100,60");
    hub.stop().await
}

/// A lamp keeps how bright it was while it is off, also if that is not at all.
#[tokio::test]
async fn a_color_is_seen_on_a_light_that_was_dimmed_to_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let values = json!({ "Dimmer": 0, "Color": "000000", "HSBColor": "210,100,0" });
    let hub = Hub::start(&scratch).await?;
    let mut lamp = light(&values).plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    hub.call("light.turn_on", LAMP, json!({ "color_name": "blue" }))
        .await?;
    let command = lamp.command().await?;
    assert_eq!(command.topic, "cmnd/lamp/HSBColor");
    assert_eq!(command.payload, "240,100,100");
    hub.stop().await
}

/// It has said how bright it is, and not whether it shows a color or white.
#[tokio::test]
async fn a_light_does_not_say_that_it_is_white_before_it_has() -> TestResult {
    let scratch = Scratch::new()?;
    let white = json!({ "Dimmer": 60, "Color": "00000099", "HSBColor": "0,0,0", "White": 60 });
    let (hub, lamp) = home_with(&scratch, &white).await?;
    let mut lamp = lamp.unplug().await?;
    hub.until_it_is(LAMP, "unavailable").await?;
    lamp.is_taciturn = true;
    let lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "on").await?;
    lamp.says("stat/lamp/RESULT", r#"{"POWER":"ON","Dimmer":60}"#)?;
    let brightness = |hub: &Hub| hub.attributes(LAMP)["brightness"].clone();
    hub.until("the brightness", |hub| brightness(hub) == json!(153))
        .await?;
    assert_eq!(hub.attributes(LAMP)["color_mode"], Value::Null);
    lamp.reports()?;
    hub.until("white", |hub| {
        hub.attributes(LAMP)["color_mode"] == json!("white")
    })
    .await?;
    hub.stop().await
}

/// A device counts brightness in percent, the home from 1 to 255.
#[tokio::test]
async fn every_brightness_comes_back_as_it_went() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut lamp) = home_with(&scratch, &json!({ "Dimmer": 50 })).await?;
    let shown = |hub: &Hub| hub.attributes(LAMP)["brightness"].as_u64();
    let mut before = 0;
    for percent in 1..=100_u8 {
        lamp.says(
            "stat/lamp/RESULT",
            &json!({ "Dimmer": percent }).to_string(),
        )?;
        // As Home Assistant rounds: 76.5 is 76, and 25.5 is 26.
        let expected = u64::from(percent) * 255;
        let expected = match (expected / 100, expected % 100) {
            (whole, 0..50) => whole,
            (whole, 50) => whole + whole % 2,
            (whole, _) => whole + 1,
        };
        assert!(expected > before, "two values for {percent} percent");
        before = expected;
        hub.until("the brightness", |hub| shown(hub) == Some(expected))
            .await?;
        let data = json!({ "brightness": expected });
        hub.call("light.turn_on", LAMP, data).await?;
        let command = lamp.command().await?;
        assert_eq!(command.payload, percent.to_string(), "{expected} of 255");
        lamp.command().await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn every_brightness_the_home_can_want_is_the_nearest_one_the_light_has() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut lamp) = home_with(&scratch, &json!({ "Dimmer": 50 })).await?;
    for brightness in 1..=255_u8 {
        let data = json!({ "brightness": brightness });
        hub.call("light.turn_on", LAMP, data).await?;
        let percent: f64 = lamp.command().await?.payload.parse()?;
        // The least it can do is 1 percent. 0 would switch it off.
        let expected = (f64::from(brightness) / 2.55).round().max(1.0);
        assert!((percent - expected).abs() < 0.1, "{brightness}: {percent}");
        lamp.command().await?;
    }
    hub.stop().await
}

/// The values of a lamp that has just come back are not known before it has
/// said them, also when it was only switched.
#[tokio::test]
async fn a_light_that_has_only_said_that_it_is_on_has_no_brightness_yet() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, lamp) = home_with(&scratch, &json!({ "Dimmer": 40 })).await?;
    let mut lamp = lamp.unplug().await?;
    hub.until_it_is(LAMP, "unavailable").await?;
    lamp.is_taciturn = true;
    let lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "on").await?;
    let nothing_yet = json!({
        "supported_color_modes": ["brightness"], "color_mode": null, "brightness": null,
    });
    assert_eq!(hub.attributes(LAMP), nothing_yet);
    lamp.reports()?;
    hub.until("the brightness", |hub| {
        hub.attributes(LAMP)["brightness"] == json!(102)
    })
    .await?;
    hub.stop().await
}

#[tokio::test]
async fn a_lamp_on_a_relay_is_no_light() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    assert_eq!(hub.state(LAMP), None);
    hub.stop().await
}

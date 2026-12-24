// SPDX-License-Identifier: Apache-2.0
//! Lamps and switches.

use crate::support::{House, TestResult};
use serde_json::{Value, json};

#[tokio::test]
async fn a_lamp_looks_as_in_home_assistant() -> TestResult {
    let house = House::start().await?;
    let names = ["supported_color_modes", "color_mode", "brightness"];
    let shown = |id| house.attributes(id, &names);
    assert_eq!(
        shown("light.kitchen_ceiling"),
        json!({ "supported_color_modes": ["brightness"], "color_mode": "brightness", "brightness": 204 })
    );
    assert_eq!(
        shown("light.bedroom_ceiling"),
        json!({ "supported_color_modes": ["brightness"], "color_mode": null, "brightness": null })
    );
    let white = [
        "supported_color_modes",
        "color_mode",
        "brightness",
        "color_temp_kelvin",
        "min_color_temp_kelvin",
        "max_color_temp_kelvin",
    ];
    assert_eq!(
        house.attributes("light.reading_lamp", &white),
        json!({
            "supported_color_modes": ["color_temp"], "color_mode": "color_temp", "brightness": 102,
            "color_temp_kelvin": 3000, "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 6000,
        })
    );
    // The white as a colour. The numbers are those that Home Assistant has for
    // 3000 kelvin.
    let color = ["hs_color", "rgb_color", "xy_color", "supported_features"];
    assert_eq!(
        house.attributes("light.reading_lamp", &color),
        json!({
            "hs_color": [27.825, 56.895], "rgb_color": [255, 177, 110],
            "xy_color": [0.496, 0.383], "supported_features": 0,
        })
    );
    house.point.says("Reading lamp", 256, "0")?;
    house.until_state("light.reading_lamp", "off").await?;
    assert_eq!(
        house.attributes("light.reading_lamp", &color[..3]),
        json!({ "hs_color": null, "rgb_color": null, "xy_color": null })
    );
    for id in ["light.kitchen_ceiling", "lock.front_door"] {
        assert_eq!(house.attribute(id, "supported_features"), json!(0), "{id}");
    }
    assert_eq!(
        house.attribute("switch.coffee_machine", "device_class"),
        json!("switch")
    );
    house.stop().await
}

/// Somebody presses the switch at the wall: the home knows within a second.
#[tokio::test]
async fn the_home_follows_the_switch_at_the_wall() -> TestResult {
    let house = House::start().await?;
    let started = std::time::Instant::now();
    house.point.says("Kitchen ceiling", 256, "0")?;
    house.until_state("light.kitchen_ceiling", "off").await?;
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(
        house.attribute("light.kitchen_ceiling", "brightness"),
        Value::Null
    );
    house.point.says("Kitchen ceiling", 272, "33.0709")?;
    house.point.says("Kitchen ceiling", 256, "1")?;
    house
        .until_has("light.kitchen_ceiling", "brightness", &json!(84))
        .await?;
    // What cannot be is not known.
    house.point.says("Kitchen ceiling", 272, "250")?;
    house
        .until_has("light.kitchen_ceiling", "brightness", &Value::Null)
        .await?;
    house.point.says("Kitchen ceiling", 256, "maybe")?;
    house
        .until_state("light.kitchen_ceiling", "unknown")
        .await?;
    house.stop().await
}

/// Every percent there is comes back as it went.
#[tokio::test]
async fn every_brightness_comes_back_as_it_went() -> TestResult {
    let house = House::start().await?;
    let id = "light.bedroom_ceiling";
    house.point.says("Bedroom ceiling", 256, "1")?;
    for percent in 1..=100 {
        house
            .point
            .says("Bedroom ceiling", 272, &percent.to_string())?;
        // As `value_to_brightness` of Home Assistant has it, rounded to the
        // even neighbour.
        let exact = f64::from(percent) * 255.0 / 100.0;
        let shown = json!(exact.round_ties_even());
        house
            .until("the brightness is there", || {
                house.attribute(id, "brightness").as_f64() == shown.as_f64()
            })
            .await?;
        let data = json!({ "brightness": house.attribute(id, "brightness") });
        house.call("light.turn_on", id, data).await?;
        let last = house.point.commands("Bedroom ceiling").pop();
        assert_eq!(last, Some((17, percent.to_string())));
    }
    house.stop().await
}

/// A lamp behind a dimmer that is set to only switch.
#[tokio::test]
async fn a_lamp_that_cannot_be_dimmed_switches_on() -> TestResult {
    let mut known = crate::house::house();
    let lamp = &mut known[crate::house::UUID]["devices"][crate::house::serial(26)];
    if let Some(inputs) = lamp["channels"]["ch0000"]["inputs"].as_object_mut() {
        inputs.retain(|_, point| point["pairingID"] == json!(1));
    }
    let point = crate::point::AccessPoint::with(known).await?;
    let house = House::with(point, crate::support::quick()).await?;
    let data = json!({ "brightness": 100 });
    house
        .call("light.turn_on", "light.bedroom_ceiling", data)
        .await?;
    let written = house.point.commands("Bedroom ceiling");
    assert_eq!(written, [(1, "1".to_owned())]);
    house.stop().await
}

/// Kelvin in the home are a part of what the lamp can do in free@home.
#[tokio::test]
async fn a_white_can_be_warm_and_cold() -> TestResult {
    let house = House::start().await?;
    let id = "light.reading_lamp";
    for (data, kelvin, written) in [
        (json!({ "color_temp_kelvin": 5000 }), 5000, vec![(22, "75")]),
        (json!({ "color_temp_kelvin": 1000 }), 2000, vec![(22, "0")]),
        (
            json!({ "color_temp_kelvin": 9000 }),
            6000,
            vec![(22, "100")],
        ),
        // The brightness first: it switches the lamp on.
        (
            json!({ "color_temp_kelvin": 4000, "brightness_pct": 60 }),
            4000,
            vec![(17, "60"), (22, "50")],
        ),
    ] {
        let before = house.point.commands("Reading lamp").len();
        house.call("light.turn_on", id, data).await?;
        let new = house.point.commands("Reading lamp").split_off(before);
        let written = written
            .into_iter()
            .map(|(at, value)| (at, value.to_owned()));
        assert_eq!(new, written.collect::<Vec<_>>());
        house
            .until_has(id, "color_temp_kelvin", &json!(kelvin))
            .await?;
    }
    // One that is off goes on for it.
    house.call("light.turn_off", id, Value::Null).await?;
    house.until_state(id, "off").await?;
    let before = house.point.commands("Reading lamp").len();
    let data = json!({ "color_temp_kelvin": 3000 });
    house.call("light.turn_on", id, data).await?;
    let new = house.point.commands("Reading lamp").split_off(before);
    assert_eq!(new, [(1, "1".to_owned()), (22, "25".to_owned())]);
    house.until_state(id, "on").await?;
    house.stop().await
}

/// A lamp that does not say how warm and how cold it can be is a dimmer.
#[tokio::test]
async fn a_white_without_limits_is_only_dimmed() -> TestResult {
    let mut known = crate::house::house();
    let lamp = &mut known[crate::house::UUID]["devices"][crate::house::serial(3)];
    lamp["channels"]["ch0000"]["parameters"] = json!({ "par00f5": "2000", "par00f6": "2000" });
    let point = crate::point::AccessPoint::with(known).await?;
    let house = House::with(point, crate::support::quick()).await?;
    let modes = house.attribute("light.reading_lamp", "supported_color_modes");
    assert_eq!(modes, json!(["brightness"]));
    house.stop().await
}

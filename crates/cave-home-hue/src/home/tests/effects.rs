// SPDX-License-Identifier: Apache-2.0
//! Slowly on and off, effects of a lamp's own, and flashing.

use super::house::{House, house};
use super::support::{TestError, TestResult};
use serde_json::{Value, json};

const LAMP: &str = "light.lamp_1";

/// A house whose first lamp has effects and can flash, and whose third can
/// only be on and off.
fn with_effects() -> Vec<Value> {
    let mut known = house(3, &["Kitchen"]);
    for light in &mut known {
        if light["id"] == json!("l1") {
            light["alert"] = json!({"action_values": ["breathe"]});
            light["effects"] = json!({
                "status": "no_effect", "status_values": ["no_effect", "candle", "fire"],
                "effect_values": ["no_effect", "candle", "fire"],
            });
            light["timed_effects"] = json!({
                "status": "no_effect", "status_values": ["no_effect", "sunrise"],
                "effect_values": ["no_effect", "sunrise"],
            });
        }
        if light["id"] == json!("l3") {
            if let Some(light) = light.as_object_mut() {
                light.retain(|name, _| !name.contains("color") && name != "dimming");
            }
        }
    }
    known
}

/// Ask `service` of the lamp `id`, and return what the bridge was asked for.
async fn asked(
    house: &House,
    service: &str,
    id: &str,
    mut data: Value,
) -> Result<Vec<(String, Value)>, TestError> {
    let before = house.bridge.commands().len();
    data["entity_id"] = json!(id);
    house.light(service, data).await?;
    let commands = house.bridge.commands().split_off(before);
    let body = |path: &str| path.trim_start_matches("/clip/v2/resource/").to_owned();
    Ok(commands
        .into_iter()
        .map(|command| (body(&command.path), command.body))
        .collect())
}

async fn has(house: &House, name: &str, value: Value) -> TestResult {
    house
        .until(&format!("{name} is {value}"), || {
            house.attribute(LAMP, name).is_ok_and(|now| now == value)
        })
        .await
}

fn one(path: &str, body: Value) -> Vec<(String, Value)> {
    vec![(path.to_owned(), body)]
}

#[tokio::test]
async fn a_lamp_says_what_it_can_do() -> TestResult {
    let house = House::start(with_effects()).await?;
    assert_eq!(house.attribute(LAMP, "supported_features")?, json!(44));
    let effects = json!(["off", "candle", "fire", "sunrise"]);
    assert_eq!(house.attribute(LAMP, "effect_list")?, effects);
    assert_eq!(house.attribute(LAMP, "effect")?, Value::Null);
    house.light("turn_on", json!({ "entity_id": LAMP })).await?;
    has(&house, "effect", json!("off")).await?;

    // A lamp without them does not speak of effects.
    for (id, features) in [
        ("light.lamp_2", 32),
        ("light.lamp_3", 0),
        ("light.kitchen", 40),
    ] {
        let found = house.attribute(id, "supported_features")?;
        assert_eq!(found, json!(features), "{id}");
        assert!(house.attribute(id, "effect_list").is_err());
        assert!(house.attribute(id, "effect").is_err());
    }
    house.stop().await
}

#[tokio::test]
async fn a_lamp_takes_its_time() -> TestResult {
    let house = House::start(with_effects()).await?;
    let on = json!({"on": true});
    for (seconds, milliseconds) in [
        (json!(2.34), 2300),
        (json!(0), 0),
        (json!("4"), 4000),
        // More than the bridge takes.
        (json!(6500), 6_000_000),
    ] {
        let data = json!({"brightness": 51, "transition": seconds});
        assert_eq!(
            asked(&house, "turn_on", LAMP, data).await?,
            one(
                "light/l1",
                json!({
                    "on": on, "dimming": {"brightness": 20.0},
                    "dynamics": {"duration": milliseconds},
                })
            )
        );
    }
    assert_eq!(
        asked(&house, "turn_on", "light.kitchen", json!({"transition": 1})).await?,
        one(
            "grouped_light/r1-lamps",
            json!({"on": on, "dynamics": {"duration": 1000}})
        )
    );
    // One that cannot be dimmed goes on at once.
    assert_eq!(
        asked(&house, "turn_on", "light.lamp_3", json!({"transition": 1})).await?,
        one("light/l3", json!({ "on": on }))
    );
    house.stop().await
}

/// The bridge keeps the last moment of a slow end as the brightness.
#[tokio::test]
async fn a_lamp_that_went_off_slowly_is_as_bright_again_as_before() -> TestResult {
    let house = House::start(with_effects()).await?;
    let (on, off) = (json!({"on": true}), json!({"on": false}));
    for (id, resource) in [(LAMP, "l1"), ("light.kitchen", "r1-lamps")] {
        let kind = if id == LAMP { "light" } else { "grouped_light" };
        let path = format!("{kind}/{resource}");
        asked(&house, "turn_on", id, json!({"brightness": 204})).await?;
        house.is(id, "on").await?;
        has(&house, "brightness", json!(204)).await?;
        assert_eq!(
            asked(&house, "turn_off", id, json!({"transition": 3})).await?,
            one(&path, json!({"on": off, "dynamics": {"duration": 3000}}))
        );
        house.is(id, "off").await?;
        house.bridge.happens(
            "update",
            &json!([{"id": "l1", "type": "light", "dimming": {"brightness": 1.0}}]),
        )?;
        assert_eq!(
            asked(&house, "turn_on", id, json!({})).await?,
            one(&path, json!({"on": on, "dimming": {"brightness": 80.0}}))
        );
        house.is(id, "on").await?;
        // That is over once it is on, whoever has switched it.
        asked(&house, "turn_off", id, json!({})).await?;
        house.is(id, "off").await?;
        assert_eq!(
            asked(&house, "turn_on", id, json!({})).await?,
            one(&path, json!({ "on": on }))
        );
        house.is(id, "on").await?;
    }
    house.stop().await
}

#[tokio::test]
async fn a_lamp_has_effects_of_its_own() -> TestResult {
    let house = House::start(with_effects()).await?;
    let on = json!({"on": true});
    // Without an effect there is none to end.
    assert_eq!(
        asked(&house, "turn_on", LAMP, json!({"effect": "off"})).await?,
        one("light/l1", json!({ "on": on }))
    );
    // The effect is in the colour that somebody wants, and begins at once.
    let red = json!({"xy": {"x": 0.701, "y": 0.299}});
    let data = json!({"effect": "candle", "brightness": 255, "color_name": "red", "transition": 2});
    assert_eq!(
        asked(&house, "turn_on", LAMP, data).await?,
        one(
            "light/l1",
            json!({
                "on": on, "dimming": {"brightness": 100.0}, "color": red,
                "effects_v2": {"action": {"effect": "candle", "parameters": {"color": red}}},
            })
        )
    );
    has(&house, "effect", json!("candle")).await?;
    let data = json!({"effect": "off", "transition": 2});
    assert_eq!(
        asked(&house, "turn_on", LAMP, data).await?,
        one(
            "light/l1",
            json!({
                "on": on, "effects": {"effect": "no_effect"}, "dynamics": {"duration": 2000},
            })
        )
    );
    has(&house, "effect", json!("off")).await?;

    // A sunrise takes ten minutes, or as long as somebody says.
    for (data, milliseconds) in [
        (json!({"effect": "sunrise"}), 600_000),
        (json!({"effect": "sunrise", "transition": 1800}), 1_800_000),
    ] {
        assert_eq!(
            asked(&house, "turn_on", LAMP, data).await?,
            one(
                "light/l1",
                json!({
                    "on": on, "timed_effects": {"effect": "sunrise", "duration": milliseconds},
                })
            )
        );
        has(&house, "effect", json!("sunrise")).await?;
    }
    assert_eq!(
        asked(&house, "turn_on", LAMP, json!({"effect": "off"})).await?,
        one(
            "light/l1",
            json!({"on": on, "timed_effects": {"effect": "no_effect"}})
        )
    );
    has(&house, "effect", json!("off")).await?;

    // An effect it does not have.
    let refused = asked(&house, "turn_on", LAMP, json!({"effect": "disco"})).await;
    let refused = refused.err().ok_or("it was asked for")?.to_string();
    assert!(refused.contains("cannot do that"), "{refused}");
    house.stop().await
}

/// From an effect to a colour: the colour alone would be ignored while the
/// effect goes on.
#[tokio::test]
async fn an_effect_ends_with_a_colour() -> TestResult {
    let house = House::start(with_effects()).await?;
    asked(&house, "turn_on", LAMP, json!({"effect": "fire"})).await?;
    has(&house, "effect", json!("fire")).await?;
    let data = json!({"effect": "off", "xy_color": [0.5, 0.4]});
    let color = json!({"xy": {"x": 0.5, "y": 0.4}});
    assert_eq!(
        asked(&house, "turn_on", LAMP, data).await?,
        one(
            "light/l1",
            json!({
                "on": {"on": true}, "color": color,
                "effects_v2": {"action": {"effect": "no_effect", "parameters": {"color": color}}},
            })
        )
    );
    house.stop().await
}

#[tokio::test]
async fn a_lamp_flashes_and_is_told_nothing_else_with_it() -> TestResult {
    let house = House::start(with_effects()).await?;
    let breathe = json!({"alert": {"action": "breathe"}});
    let identify = json!({"identify": {"action": "identify"}});
    let long = json!({"flash": "long", "brightness": 10});
    assert_eq!(
        asked(&house, "turn_on", LAMP, long.clone()).await?,
        one("light/l1", breathe.clone())
    );
    for service in ["turn_on", "turn_off"] {
        assert_eq!(
            asked(&house, service, LAMP, json!({"flash": "short"})).await?,
            one("device/d1", identify.clone())
        );
    }
    assert_eq!(
        asked(&house, "turn_on", "light.kitchen", long).await?,
        one("grouped_light/r1-lamps", breathe)
    );
    let each = asked(
        &house,
        "turn_on",
        "light.kitchen",
        json!({"flash": "short"}),
    )
    .await?;
    let paths: Vec<&str> = each.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["device/d1", "device/d2", "device/d3"]);
    assert!(each.iter().all(|(_, body)| *body == identify));
    // One that cannot goes on, as the home does it for every lamp.
    assert_eq!(
        asked(&house, "turn_on", "light.lamp_2", json!({"flash": "long"})).await?,
        one("light/l2", json!({"on": {"on": true}}))
    );
    house.stop().await
}

/// The lamps of a room go off with it, and each of them has been as bright as
/// it was.
#[tokio::test]
async fn a_lamp_of_a_room_that_went_off_slowly_is_as_bright_as_before() -> TestResult {
    let house = House::start(with_effects()).await?;
    let (on, off) = (json!({"on": true}), json!({"on": false}));
    asked(&house, "turn_on", LAMP, json!({"brightness": 204})).await?;
    has(&house, "brightness", json!(204)).await?;
    house.is("light.kitchen", "off").await?;
    asked(&house, "turn_on", "light.lamp_2", json!({"brightness": 51})).await?;
    house.is("light.lamp_2", "on").await?;
    assert_eq!(
        asked(
            &house,
            "turn_off",
            "light.kitchen",
            json!({"transition": 3})
        )
        .await?,
        one(
            "grouped_light/r1-lamps",
            json!({"on": off, "dynamics": {"duration": 3000}})
        )
    );
    for (id, resource) in [(LAMP, "l1"), ("light.lamp_2", "l2")] {
        house.is(id, "off").await?;
        let dark = json!([{"id": resource, "type": "light", "dimming": {"brightness": 1.0}}]);
        house.bridge.happens("update", &dark)?;
    }
    for (id, resource, percent) in [(LAMP, "l1", 80.0), ("light.lamp_2", "l2", 20.0)] {
        assert_eq!(
            asked(&house, "turn_on", id, json!({})).await?,
            one(
                &format!("light/{resource}"),
                json!({"on": on, "dimming": {"brightness": percent}})
            )
        );
    }
    house.stop().await
}

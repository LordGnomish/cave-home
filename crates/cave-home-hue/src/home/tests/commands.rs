// SPDX-License-Identifier: Apache-2.0
//! What the home asks of the bridge, and what it hears back.

use super::bridge::{Obeys, Seen};
use super::house::{House, ROOMS, house, quick};
use super::support::{TestError, TestResult, within};
use crate::home::devices::Pace;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn bodies(commands: &[Seen]) -> Vec<(&str, Value)> {
    commands
        .iter()
        .map(|command| (command.path.as_str(), command.body.clone()))
        .collect()
}

/// The error of `call`, which has to be one.
fn refusal(call: Result<(), TestError>) -> Result<String, TestError> {
    match call {
        Ok(()) => Err("the call was answered with yes".into()),
        Err(error) => Ok(error.to_string()),
    }
}

#[tokio::test]
async fn a_lamp_is_switched_and_dimmed() -> TestResult {
    let house = House::start(house(1, &["Kitchen"])).await?;
    let lamp = "light.lamp_1";
    house.light("turn_on", json!({"entity_id": lamp})).await?;
    house.is(lamp, "on").await?;
    house
        .light("turn_on", json!({"entity_id": lamp, "brightness": 51}))
        .await?;
    house
        .until("the lamp is dimmed", || {
            house
                .attribute(lamp, "brightness")
                .is_ok_and(|value| value == json!(51))
        })
        .await?;
    house.light("toggle", json!({"entity_id": lamp})).await?;
    house.is(lamp, "off").await?;
    assert_eq!(house.attribute(lamp, "brightness")?, Value::Null);
    let path = "/clip/v2/resource/light/l1";
    assert_eq!(
        bodies(&house.bridge.commands()),
        [
            (path, json!({"on": {"on": true}})),
            (
                path,
                json!({"on": {"on": true}, "dimming": {"brightness": 20.0}})
            ),
            (path, json!({"on": {"on": false}})),
        ]
    );
    house.stop().await
}

#[tokio::test]
async fn a_room_is_switched_with_one_command() -> TestResult {
    let house = House::start(house(6, &["Kitchen", "Hall"])).await?;
    let data = json!({"entity_id": "light.kitchen", "brightness_pct": 100});
    house.light("turn_on", data).await?;
    for id in [
        "light.kitchen",
        "light.lamp_1",
        "light.lamp_3",
        "light.lamp_5",
    ] {
        house.is(id, "on").await?;
    }
    assert!(house.home.states().is_state("light.lamp_2", "off"));
    assert_eq!(
        bodies(&house.bridge.commands()),
        [(
            "/clip/v2/resource/grouped_light/r1-lamps",
            json!({"on": {"on": true}, "dimming": {"brightness": 100.0}})
        )]
    );
    house.stop().await
}

#[tokio::test]
async fn a_lamp_is_given_a_colour_and_a_white() -> TestResult {
    let house = House::start(house(1, &["Kitchen"])).await?;
    let lamp = "light.lamp_1";
    house
        .light(
            "turn_on",
            json!({"entity_id": lamp, "rgb_color": [255, 120, 0]}),
        )
        .await?;
    house
        .until("the lamp has its colour", || {
            house
                .attribute(lamp, "color_mode")
                .is_ok_and(|value| value == json!("xy"))
        })
        .await?;
    assert_eq!(house.attribute(lamp, "xy_color")?, json!([0.621, 0.367]));
    assert_eq!(house.attribute(lamp, "color_temp_kelvin")?, Value::Null);

    // 1000 K is more than the lamp can: it is as warm as it gets.
    for (kelvin, mirek, shown) in [(2700, 370, 2702), (1000, 500, 2000)] {
        house
            .light(
                "turn_on",
                json!({"entity_id": lamp, "color_temp_kelvin": kelvin}),
            )
            .await?;
        house
            .until("the lamp has its white", || {
                let found = house.attribute(lamp, "color_temp_kelvin");
                found.is_ok_and(|value| value == json!(shown))
            })
            .await?;
        assert_eq!(house.attribute(lamp, "color_mode")?, json!("color_temp"));
        let last = house.bridge.commands().pop().ok_or("no command")?;
        assert_eq!(
            last.body,
            json!({"on": {"on": true}, "color_temperature": {"mirek": mirek}})
        );
    }
    house.stop().await
}

#[tokio::test]
async fn a_lamp_is_asked_for_a_colour_as_far_as_it_has_any() -> TestResult {
    let mut known = house(3, &["Kitchen"]);
    for light in &mut known {
        let without = match light["id"].as_str() {
            Some("l1") => &["color_temperature"][..],
            Some("l2") => &["color"],
            Some("l3") => &["color", "color_temperature"],
            _ => continue,
        };
        if let Some(light) = light.as_object_mut() {
            light.retain(|name, _| !without.contains(&name.as_str()));
        }
    }
    let house = House::start(known).await?;
    let on = json!({"on": true});
    // The colour that is next to the white, the white that is next to the
    // colour, and nothing but on for a lamp that has neither.
    for (lamp, asked, sent) in [
        (
            "light.lamp_1",
            json!({"color_temp_kelvin": 2732}),
            json!({"on": on, "color": {"xy": {"x": 0.522, "y": 0.387}}}),
        ),
        (
            "light.lamp_2",
            json!({"color_name": "orange"}),
            json!({"on": on, "color_temperature": {"mirek": 500}}),
        ),
        (
            "light.lamp_3",
            json!({"color_name": "orange"}),
            json!({ "on": on }),
        ),
    ] {
        let mut data = asked;
        data["entity_id"] = json!(lamp);
        house.light("turn_on", data).await?;
        house.is(lamp, "on").await?;
        let last = house.bridge.commands().pop().ok_or("no command")?;
        assert_eq!(last.body, sent, "{lamp}");
    }
    house.stop().await
}

#[tokio::test]
async fn the_state_is_what_the_bridge_says_and_not_what_was_asked() -> TestResult {
    let house = House::start(house(2, &["Kitchen"])).await?;
    house
        .bridge
        .behave(|manners| manners.obeys = Obeys::Silently);
    house
        .light("turn_on", json!({"entity_id": "light.lamp_1"}))
        .await?;
    assert_eq!(house.bridge.commands().len(), 1);
    house.bridge.behave(|manners| manners.obeys = Obeys::Aloud);
    // The bridge has taken it. What it says next is about another lamp.
    house
        .light("turn_on", json!({"entity_id": "light.lamp_2"}))
        .await?;
    house.is("light.lamp_2", "on").await?;
    assert!(house.home.states().is_state("light.lamp_1", "off"));
    house.stop().await
}

#[tokio::test]
async fn a_command_that_fails_says_so() -> TestResult {
    let house = House::start(house(1, &["Kitchen"])).await?;
    let on = json!({"entity_id": "light.lamp_1"});
    let error = json!({"errors": [{"description": "no such thing"}], "data": []});
    for status in [400, 404, 207] {
        house
            .bridge
            .behave(|manners| manners.refusal = Some((status, error.clone())));
        let refused = refusal(house.light("turn_on", on.clone()).await)?;
        assert!(refused.contains("no such thing"), "{refused}");
    }
    // It is taken, and the bridge is not sure that it helps.
    let unsure = json!({
        "errors": [{"description": "device (light) l1 is off, command may not have effect"}],
        "data": [{"rid": "l1", "rtype": "light"}],
    });
    house
        .bridge
        .behave(|manners| manners.refusal = Some((207, unsure)));
    house.light("turn_on", on.clone()).await?;

    // Too much at once: it is tried again.
    house
        .bridge
        .behave(|manners| (manners.refusal, manners.busy) = (None, 2));
    house.light("turn_on", on).await?;
    house.is("light.lamp_1", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_bridge_that_does_not_answer_keeps_nobody_waiting_for_ever() -> TestResult {
    let house = House::start(house(20, &["Kitchen"])).await?;
    house.bridge.behave(|manners| manners.obeys = Obeys::Never);
    let started = Instant::now();
    let refused = refusal(house.light("turn_on", json!({"entity_id": "all"})).await)?;
    // One of them has waited in vain, and the others have not tried.
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert!(refused.contains("light.lamp_20"), "{refused}");
    assert!(house.bridge.commands().len() < 5);
    // It is there all the same, so everything goes on.
    house.bridge.behave(|manners| manners.obeys = Obeys::Aloud);
    house.is("light.lamp_1", "off").await?;
    let on = json!({"entity_id": "light.lamp_1"});
    let again = async {
        while house.light("turn_on", on.clone()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    within(again).await?;
    house.is("light.lamp_1", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn the_bridge_gets_no_more_at_once_than_it_can_take() -> TestResult {
    let pace = Pace {
        group_gap: Duration::from_millis(300),
        ..quick()
    };
    let house = House::start_at(house(16, &ROOMS), pace).await?;
    house.light("turn_on", json!({"entity_id": "all"})).await?;
    let commands = house.bridge.commands();
    assert_eq!(commands.len(), 24);
    for (part, gap) in [
        ("/light/", pace.light_gap),
        ("/grouped_light/", pace.group_gap),
    ] {
        let times: Vec<Instant> = commands
            .iter()
            .filter(|command| command.path.contains(part))
            .map(|command| command.at)
            .collect();
        for (place, pair) in times.windows(2).enumerate() {
            // It is the time of arrival, which is not quite that of sending.
            let between = pair[1] - pair[0] + Duration::from_millis(50);
            assert!(between >= gap, "{part} {place}: {between:?}");
        }
        // No single gap says much: all of them together do.
        let all = times[times.len() - 1] - times[0] + Duration::from_millis(50);
        assert!(
            all >= gap * u32::try_from(times.len() - 1)?,
            "{part}: {all:?}"
        );
    }
    house.stop().await
}

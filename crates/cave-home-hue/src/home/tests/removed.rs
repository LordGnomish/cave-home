// SPDX-License-Identifier: Apache-2.0
//! Somebody has removed a thing of the bridge from the home. The others stay
//! as they are.

use super::house::{House, house, lamp, sensors};
use super::support::TestResult;
use crate::home::HueStatus;
use cave_home_hub::{Attributes, NewEntity};
use serde_json::json;

fn switched_on(light: &str) -> serde_json::Value {
    json!([{"id": light, "type": "light", "on": {"on": true}}])
}

#[tokio::test]
async fn the_others_go_away_and_come_back_with_the_bridge() -> TestResult {
    let mut house = House::start(house(3, &["Kitchen"])).await?;
    house.home.remove_entity("light.lamp_1")?;
    house.bridge.goes_away().await;
    house.is("light.lamp_2", "unavailable").await?;
    house.is("light.lamp_3", "unavailable").await?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::Away
        })
        .await?;
    house.bridge.comes_back().await?;
    house.is("light.lamp_2", "off").await?;
    house.bridge.happens("update", &switched_on("l3"))?;
    house.is("light.lamp_3", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn the_others_change_when_it_does_and_when_the_bridge_loses_it() -> TestResult {
    let house = House::start(house(3, &["Kitchen"])).await?;
    house.home.remove_entity("light.lamp_1")?;
    house.bridge.happens("update", &switched_on("l1"))?;
    house.bridge.happens("update", &switched_on("l2"))?;
    house.is("light.lamp_2", "on").await?;
    let gone = json!([{"id": "l1", "type": "light"}, {"id": "d1", "type": "device"}]);
    house.bridge.happens("delete", &gone)?;
    house.bridge.happens("update", &switched_on("l3"))?;
    house.is("light.lamp_3", "on").await?;
    assert!(house.home.entities().get("light.lamp_1").is_none());
    house.stop().await
}

#[tokio::test]
async fn a_button_can_be_pressed_that_the_home_does_not_show() -> TestResult {
    let mut known = house(1, &["Kitchen"]);
    known.extend(sensors());
    let house = House::start(known).await?;
    house.home.remove_entity("event.switch_button_1")?;
    let report = json!({"event": "initial_press", "updated": "2026-12-23T10:00:00Z"});
    house.bridge.happens(
        "update",
        &json!([{
            "id": "button1", "type": "button",
            "button": {"button_report": report, "last_event": "initial_press"},
        }]),
    )?;
    house.bridge.happens("update", &switched_on("l1"))?;
    house.is("light.lamp_1", "on").await?;
    house.stop().await
}

/// Its id is free then, and somebody else may have it.
#[tokio::test]
async fn it_writes_nothing_to_what_has_its_id_now() -> TestResult {
    let mut house = House::start(house(2, &["Kitchen"])).await?;
    house.home.remove_entity("light.lamp_1")?;
    let other = NewEntity {
        platform: "example".to_owned(),
        unique_id: "another lamp".to_owned(),
        domain: "light".to_owned(),
        name: "Lamp 1".to_owned(),
        device: None,
    };
    assert_eq!(house.home.add_entity(other, None)?, "light.lamp_1");
    house
        .home
        .report("light.lamp_1", "example", Attributes::new())?;

    house.bridge.happens("update", &switched_on("l1"))?;
    house.bridge.happens("update", &switched_on("l2"))?;
    house.is("light.lamp_2", "on").await?;
    assert_eq!(house.state("light.lamp_1")?.state, "example");
    // The room does not count it among its lamps.
    let lamps = house.attribute("light.kitchen", "entity_id")?;
    assert_eq!(lamps, json!(["light.lamp_2"]));

    house.bridge.goes_away().await;
    house.is("light.lamp_2", "unavailable").await?;
    assert_eq!(house.state("light.lamp_1")?.state, "example");
    house.bridge.comes_back().await?;
    house.is("light.lamp_2", "on").await?;
    let gone = json!([{"id": "l1", "type": "light"}, {"id": "d1", "type": "device"}]);
    house.bridge.happens("delete", &gone)?;
    let off = json!([{"id": "l2", "type": "light", "on": {"on": false}}]);
    house.bridge.happens("update", &off)?;
    house.is("light.lamp_2", "off").await?;
    assert_eq!(house.state("light.lamp_1")?.state, "example");
    house.stop().await
}

/// Something new about it brings it back, and how it is as well.
#[tokio::test]
async fn it_comes_back_with_a_new_name_and_its_state() -> TestResult {
    let house = House::start(house(1, &["Kitchen"])).await?;
    house.home.remove_entity("light.lamp_1")?;
    let name = json!([{"id": "d1", "type": "device", "metadata": {"name": "Stove"}}]);
    house.bridge.happens("update", &name)?;
    house.is("light.stove", "off").await?;
    assert_eq!(
        house.attribute("light.kitchen", "entity_id")?,
        json!(["light.stove"])
    );
    house.stop().await
}

/// It may be another lamp of the same bridge that has its id.
#[tokio::test]
async fn another_lamp_of_the_bridge_can_have_its_id() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    house.home.remove_entity("light.lamp_1")?;
    house.bridge.happens("add", &json!(lamp(9, "Lamp 1")))?;
    house.is("light.lamp_1", "off").await?;
    house.bridge.happens("update", &switched_on("l1"))?;
    let dimmed = json!([{"id": "l9", "type": "light", "dimming": {"brightness": 40.0}}]);
    house.bridge.happens("update", &dimmed)?;
    house.bridge.happens("update", &switched_on("l9"))?;
    house.is("light.lamp_1", "on").await?;
    assert_eq!(house.attribute("light.lamp_1", "brightness")?, json!(102));
    let off = json!([{"id": "l1", "type": "light", "on": {"on": false}}]);
    house.bridge.happens("update", &off)?;
    let gone = json!([{"id": "l1", "type": "light"}, {"id": "d1", "type": "device"}]);
    house.bridge.happens("delete", &gone)?;
    let brighter = json!([{"id": "l9", "type": "light", "dimming": {"brightness": 80.0}}]);
    house.bridge.happens("update", &brighter)?;
    house
        .until("the other lamp is brighter", || {
            house
                .attribute("light.lamp_1", "brightness")
                .is_ok_and(|now| now == json!(204))
        })
        .await?;
    assert!(house.home.states().is_state("light.lamp_1", "on"));
    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    house.bridge.comes_back().await?;
    house.is("light.lamp_1", "on").await?;
    house.stop().await
}

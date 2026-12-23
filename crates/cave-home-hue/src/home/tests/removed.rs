// SPDX-License-Identifier: Apache-2.0
//! Somebody has removed a thing of the bridge from the home. The others stay
//! as they are.

use super::house::{House, house, sensors};
use super::support::TestResult;
use crate::home::HueStatus;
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

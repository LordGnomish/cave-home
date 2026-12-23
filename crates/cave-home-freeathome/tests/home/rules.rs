// SPDX-License-Identifier: Apache-2.0
//! What the home does by itself with the things of free@home, in the words of
//! an `automations.yaml`.

use crate::support::{House, TestResult};
use cave_home_automation::rules::from_text;
use serde_json::json;

const WIND: &str = "
- id: wind
  alias: Close the blinds when the wind rises
  triggers:
    - trigger: numeric_state
      entity_id: sensor.terrace_wind_speed
      above: 12
  conditions:
    - condition: state
      entity_id: cover.kitchen_blind
      state: open
  actions:
    - action: cover.close_cover
      target:
        entity_id:
          - cover.kitchen_blind
          - cover.living_room_shutter
    - action: cover.set_cover_position
      target:
        entity_id: cover.terrace_awning
      data:
        position: 0
";

fn follow(house: &House, text: &str) -> TestResult {
    let file = from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    Ok(())
}

#[tokio::test]
async fn the_blinds_close_when_the_wind_rises() -> TestResult {
    let house = House::start().await?;
    follow(&house, WIND)?;
    for speed in ["8.5", "11.9"] {
        house.point.says("Terrace", 1028, speed)?;
    }
    house.until_heard().await?;
    assert_eq!(house.point.written(), []);
    house.point.says("Terrace", 1028, "14.2")?;
    house.until_state("cover.kitchen_blind", "closing").await?;
    house
        .until_state("cover.living_room_shutter", "closing")
        .await?;
    house
        .until("the awning comes in", || {
            house.point.commands("Terrace awning") == [(35, "0".to_owned())]
        })
        .await?;
    // It blows harder, and nothing more is to be done.
    house.point.says("Terrace", 1028, "18")?;
    house.until_heard().await?;
    assert_eq!(house.point.written().len(), 3);
    house.stop().await
}

/// A wall switch of free@home switches something else, and only when somebody
/// presses it.
#[tokio::test]
async fn a_wall_switch_starts_a_rule() -> TestResult {
    let house = House::start().await?;
    follow(
        &house,
        "
- id: goodnight
  triggers:
    - trigger: state
      entity_id: event.sink_left_wall_switch
      not_from: unavailable
  conditions:
    - condition: state
      entity_id: event.sink_left_wall_switch
      attribute: event_type
      state: 'on'
  actions:
    - action: homeassistant.turn_off
      target:
        entity_id: [light.kitchen_ceiling, climate.living_room_heating]
    - action: lock.lock
      target:
        entity_id: lock.front_door
",
    )?;
    house.point.says("Sink left", 1, "1")?;
    house.until_state("light.kitchen_ceiling", "off").await?;
    house
        .until_state("climate.living_room_heating", "off")
        .await?;
    house
        .until("the door is locked", || {
            house.point.commands("Front door") == [(2, "0".to_owned())]
        })
        .await?;
    assert_eq!(
        house.attribute("event.sink_left_wall_switch", "event_type"),
        json!("on")
    );
    house.stop().await
}

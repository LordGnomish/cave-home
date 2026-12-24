// SPDX-License-Identifier: Apache-2.0
//! Automations, from the text of an `automations.yaml`.

use crate::support::{Hub, Scratch, TestResult, plug_in};
use cave_home_automation::rules;
use serde_json::json;

const RULES: &str = "
- alias: Somebody comes in
  triggers:
    - trigger: state
      entity_id: binary_sensor.door
      from: 'off'
      to: 'on'
  actions:
    - action: light.turn_on
      target:
        entity_id: light.hall_reading
      data:
        brightness: 100
- alias: Warm enough
  triggers:
    - trigger: numeric_state
      entity_id: sensor.room
      above: 22
  actions:
    - action: light.turn_off
      target:
        entity_id: light.hall_reading
";

#[tokio::test]
async fn a_door_switches_a_lamp_on_and_the_warmth_switches_it_off() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let read = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    assert_eq!(read.rules.len(), 2);
    for rule in read.rules {
        hub.home.automations().add(rule.config)?;
    }
    let mut lamp = plug_in(&hub, "reading").await?;
    let house = hub.device("house").await?;
    let door = json!({ "state_topic": "door", "name": "Door", "device_class": "door" });
    house
        .say("homeassistant/binary_sensor/door/config", door)
        .await?;
    let room = json!({
        "state_topic": "room", "name": "Room", "unit_of_measurement": "°C",
        "device_class": "temperature", "value_template": "{{ value_json.t }}",
    });
    house.say("homeassistant/sensor/room/config", room).await?;
    hub.until_it_is("sensor.room", "unknown").await?;
    house.say("door", "OFF").await?;
    house.say("room", json!({ "t": 20 })).await?;
    hub.until_it_is("sensor.room", "20").await?;
    house.say("door", "ON").await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"ON","brightness":100}"#);
    lamp.say("reading/state", json!({ "state": "ON" })).await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    house.say("room", json!({ "t": 22.5 })).await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"OFF"}"#);
    hub.stop().await
}

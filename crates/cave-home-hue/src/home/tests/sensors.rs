// SPDX-License-Identifier: Apache-2.0
//! Motion, temperature, light, battery, doors and buttons, and the rules that
//! go by them.

use super::house::{House, group, house, sensors, until};
use super::support::{TestError, TestResult, within};
use cave_home_hub::Event;
use serde_json::{Value, json};
use std::sync::Arc;

fn with_sensors(lamps: u8) -> Vec<Value> {
    let mut known = house(lamps, &["Kitchen"]);
    known.extend(sensors());
    known.extend(group("room", "r2", "Hall", &["s1"]));
    known
}

#[tokio::test]
async fn every_sensor_says_what_it_measures() -> TestResult {
    let house = House::start(with_sensors(0)).await?;
    for (id, name, state, attributes) in [
        (
            "binary_sensor.hall_sensor_motion",
            "Hall sensor Motion",
            "off",
            json!({"device_class": "motion"}),
        ),
        (
            "sensor.hall_sensor_temperature",
            "Hall sensor Temperature",
            "21.5",
            json!({"device_class": "temperature", "unit_of_measurement": "°C", "state_class": "measurement"}),
        ),
        (
            "sensor.hall_sensor_light_level",
            "Hall sensor Light level",
            "100",
            json!({"device_class": "illuminance", "unit_of_measurement": "lx", "light_level": 20001}),
        ),
        (
            "sensor.hall_sensor_battery",
            "Hall sensor Battery",
            "87",
            json!({"device_class": "battery", "unit_of_measurement": "%", "battery_state": "normal"}),
        ),
        (
            "binary_sensor.front_door_opening",
            "Front door Opening",
            "off",
            json!({"device_class": "opening"}),
        ),
        (
            "event.switch_button_1",
            "Switch Button 1",
            "unknown",
            json!({"device_class": "button", "event_type": null}),
        ),
    ] {
        let found = house.state(id)?;
        assert_eq!(
            (found.name(), found.state.as_str()),
            (name.to_owned(), state)
        );
        for (attribute, value) in attributes.as_object().into_iter().flatten() {
            assert_eq!(&house.attribute(id, attribute)?, value, "{id} {attribute}");
        }
    }
    assert_eq!(
        house.room("sensor.hall_sensor_temperature").as_deref(),
        Some("Hall")
    );

    house.bridge.happens(
        "update",
        &json!([
            {"id": "motion", "type": "motion", "motion": {
                "motion_report": {"changed": "2026-12-23T10:00:00Z", "motion": true}}},
            {"id": "contact", "type": "contact",
                "contact_report": {"changed": "2026-12-23T10:00:00Z", "state": "no_contact"}},
        ]),
    )?;
    house.is("binary_sensor.front_door_opening", "on").await?;
    house.is("binary_sensor.hall_sensor_motion", "on").await?;
    // Switched off in the Hue app: nobody knows then.
    house.bridge.happens(
        "update",
        &json!([{"id": "motion", "type": "motion", "enabled": false}]),
    )?;
    house
        .is("binary_sensor.hall_sensor_motion", "unknown")
        .await?;
    house.stop().await
}

/// Have the button `id` report `event`.
fn press(house: &House, id: &str, event: &str) -> Result<(), TestError> {
    let report = json!({"updated": "2026-12-23T10:00:00Z", "event": event});
    house.bridge.happens(
        "update",
        &json!([{"id": id, "type": "button", "button": {"button_report": report, "last_event": event}}]),
    )
}

#[tokio::test]
async fn a_button_is_an_event_of_the_home() -> TestResult {
    let house = House::start(with_sensors(0)).await?;
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let listener = move |event: &Event| {
        let _ = sender.send(event.data.clone());
    };
    let _listening = house
        .home
        .bus()
        .async_listen_dyn("hue_event", Arc::new(listener));
    let pressed = "event.switch_button_1";

    press(&house, "button1", "initial_press")?;
    let event = within(events.recv()).await?.ok_or("no event")?;
    let device = house
        .home
        .entities()
        .get(pressed)
        .and_then(|entity| entity.device_id);
    assert_eq!(
        event,
        json!({"id": "switch_button", "device_id": device, "unique_id": "button1",
            "type": "initial_press", "subtype": 1})
    );
    until("the entity has it as well", || {
        house
            .attribute(pressed, "event_type")
            .is_ok_and(|value| value == json!("initial_press"))
    })
    .await?;
    let first = house.state(pressed)?.state;
    // As Home Assistant writes it: 2026-12-23T10:00:00.123+00:00.
    assert_eq!(
        (first.len(), first.get(23..)),
        (29, Some("+00:00")),
        "{first}"
    );
    assert!(
        house
            .home
            .states()
            .is_state("event.switch_button_2", "unknown")
    );

    house.bridge.happens(
        "update",
        &json!([{"id": "dial", "type": "relative_rotary", "relative_rotary": {"rotary_report": {
            "updated": "2026-12-23T10:00:00Z", "action": "start",
            "rotation": {"direction": "clock_wise", "steps": 30, "duration": 400}}}}]),
    )?;
    let event = within(events.recv()).await?.ok_or("no event")?;
    assert_eq!(
        event,
        json!({"device_id": device, "unique_id": "dial", "type": "start",
            "subtype": "clock_wise", "duration": 400, "steps": 30})
    );
    until("the dial has turned", || {
        house
            .attribute("event.switch_dial", "steps")
            .is_ok_and(|value| value == json!(30))
    })
    .await?;

    // A look at everything finds the old report, and nobody has pressed.
    house
        .bridge
        .happens("update", &json!([{"id": "l9", "type": "light"}]))?;
    let looks = || {
        house
            .bridge
            .seen()
            .iter()
            .filter(|r| r.path == "/clip/v2/resource")
            .count()
    };
    let before = looks();
    until("it has looked", || looks() > before).await?;
    house.bridge.happens(
        "update",
        &json!([{"id": "button1", "type": "button", "metadata": {"control_id": 1}}]),
    )?;
    press(&house, "button2", "short_release")?;
    let event = within(events.recv()).await?.ok_or("no event")?;
    assert_eq!(event["unique_id"], json!("button2"));
    house.stop().await
}

#[tokio::test]
async fn rules_from_a_file_switch_the_lamps() -> TestResult {
    let house = House::start(with_sensors(2)).await?;
    let text = r#"
- alias: "Light in the kitchen when somebody is in the hall"
  triggers:
    - trigger: state
      entity_id: binary_sensor.hall_sensor_motion
      to: "on"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.lamp_1
      data:
        brightness_pct: 40

- alias: "The first button toggles the second lamp"
  triggers:
    - trigger: event
      event_type: hue_event
      event_data:
        unique_id: button1
        type: short_release
  actions:
    - action: light.toggle
      target:
        entity_id: light.lamp_2
"#;
    let file =
        cave_home_automation::rules::from_text(text).map_err(|found| format!("{found:?}"))?;
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    house.bridge.happens(
        "update",
        &json!([{"id": "motion", "type": "motion", "motion": {
            "motion_report": {"changed": "2026-12-23T10:00:00Z", "motion": true}}}]),
    )?;
    house.is("light.lamp_1", "on").await?;
    assert_eq!(house.attribute("light.lamp_1", "brightness")?, json!(102));

    for (state, times) in [("on", 1), ("off", 2)] {
        press(&house, "button1", "initial_press")?;
        press(&house, "button1", "short_release")?;
        house.is("light.lamp_2", state).await?;
        // The rule can run again when its last run is over.
        until("the rule has run", || {
            let rules = house.home.automations().list();
            rules
                .iter()
                .any(|rule| rule.run_count == times && rule.config.id.contains("button"))
        })
        .await?;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    house.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! A rule of the family, from the text of its automations.yaml.

use crate::console::Console;
use crate::house::House;
use crate::support::{Changes, TestError, TestResult, shown, until, until_it_is};
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError, Home, NewEntity};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;

const TEXT: &str = r#"
- alias: "Light in the hall when somebody rings in the dark"
  triggers:
    - trigger: state
      entity_id: event.front_door_doorbell
  conditions:
    - "{{ states('event.front_door_doorbell') not in ['unknown', 'unavailable'] }}"
    - condition: numeric_state
      entity_id: sensor.terrace_light_level
      below: 10
  actions:
    - action: light.turn_on
      target:
        entity_id: light.hall
"#;

/// A lamp of another family, which does what it is told.
struct Lamp {
    home: Home,
    id: Mutex<String>,
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let state = if matches!(command, Command::TurnOff(_)) {
            "off"
        } else {
            "on"
        };
        let told = self.home.report(&self.id.lock(), state, Attributes::new());
        Box::pin(async move { told.map_err(|error| ControlError::Unreachable(error.to_string())) })
    }
}

/// Add an entity of another family.
fn add(
    home: &Home,
    domain: &str,
    name: &str,
    lamp: Option<Arc<Lamp>>,
) -> Result<String, TestError> {
    let entity = NewEntity {
        platform: "example".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    Ok(home.add_entity(entity, lamp.map(|lamp| lamp as Arc<dyn Control>))?)
}

#[tokio::test]
async fn the_light_in_the_hall_goes_on_when_somebody_rings_after_sunset() -> TestResult {
    let house = House::start().await?;
    let home = house.home.clone();
    let lamp = Arc::new(Lamp {
        home: home.clone(),
        id: Mutex::default(),
    });
    let hall = add(&home, "light", "Hall", Some(lamp.clone()))?;
    lamp.id.lock().clone_from(&hall);
    home.report(&hall, "off", Attributes::new())?;
    let sensor = add(&home, "sensor", "Terrace light level", None)?;
    home.report(&sensor, "4200", Attributes::new())?;
    let file =
        cave_home_automation::rules::from_text(TEXT).map_err(|found| format!("{found:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    house.is_ready().await?;

    let bell = "event.front_door_doorbell";
    let mut changes = Changes::of(&home);
    let ring = |mind: &crate::console::Mind, id: &str| {
        let ring = json!({"type": "ring", "camera": "cam-door", "start": 1});
        mind.protect("add", "event", id, &ring);
    };
    let has_rung = |id: &'static str| {
        let home = home.clone();
        async move { until(&home, id, || shown(&home, bell)["event_id"] == id).await }
    };
    // By day nothing happens.
    ring(&house.console.mind, "by day");
    has_rung("by day").await?;
    home.report(&sensor, "3", Attributes::new())?;

    // In the evening the console restarts. Nobody has rung.
    let (mind, identity, address) = house.console.stop().await?;
    until_it_is(&home, bell, "unavailable").await?;
    let console = Console::again(mind, identity, address).await?;
    let house = House { console, ..house };
    house.is_ready().await?;
    until_it_is(&home, "select.front_door_recording_mode", "always").await?;
    assert_eq!(changes.so_far(&hall), ["on"; 0]);

    ring(&house.console.mind, "in the dark");
    until_it_is(&home, &hall, "on").await?;
    assert_eq!(changes.so_far(&hall), ["on"]);
    house.stop().await
}

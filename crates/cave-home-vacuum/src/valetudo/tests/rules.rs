// SPDX-License-Identifier: Apache-2.0
//! What the home does by itself with a robot, by rules as they stand in an
//! `automations.yaml`.

use super::flat::{attributes, capability, robbie, status, trouble, with};
use super::robot::TestRobot;
use super::support::{House, TestError, TestResult, with_robot};
use cave_home_automation::place::Place;
use cave_home_automation::rules::from_text;
use cave_home_presence::{Person, Phone, Presence, PresenceConfig, Seen};
use serde_json::json;

const RULES: &str = "
- id: everybody_out
  alias: Clean when everybody has left
  triggers:
    - trigger: numeric_state
      entity_id: zone.home
      below: 1
  conditions:
    - condition: state
      entity_id: vacuum.robbie
      state: docked
  actions:
    - action: vacuum.start
      target:
        entity_id: vacuum.robbie

- id: somebody_back
  triggers:
    - trigger: numeric_state
      entity_id: zone.home
      above: 0
  conditions:
    - condition: state
      entity_id: vacuum.robbie
      state: cleaning
  actions:
    - action: vacuum.return_to_base
      target:
        entity_id: vacuum.robbie

- id: kitchen_after_a_problem
  triggers:
    - trigger: state
      entity_id: vacuum.robbie
      from: error
      to: docked
  actions:
    - action: vacuum.clean_area
      target:
        entity_id: vacuum.robbie
      data:
        cleaning_area_id:
          - kitchen
";

fn add_rules(house: &House) -> TestResult {
    let file = from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    if !file.notes.is_empty() {
        return Err(format!("{:?}", file.notes).into());
    }
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    Ok(())
}

const AT_HOME: Seen = Seen::At {
    latitude: 41.01,
    longitude: 28.98,
    accuracy: 10.0,
};

/// At Galata Tower, some two kilometres from there.
const OUT: Seen = Seen::At {
    latitude: 41.0256,
    longitude: 28.9741,
    accuracy: 10.0,
};

fn family() -> Result<PresenceConfig, TestError> {
    let person = |id: &str| Person {
        id: id.to_owned(),
        name: id.to_owned(),
        devices: vec![format!("device_tracker.{id}")],
        is_followed: true,
    };
    Ok(PresenceConfig {
        // Sultanahmet Square in Istanbul.
        place: Some(Place::new(41.01, 28.98, 40.0)?),
        phones: vec![Phone::new("ayse", "ayse"), Phone::new("deniz", "deniz")],
        people: vec![person("ayse"), person("deniz")],
        ..PresenceConfig::default()
    })
}

#[tokio::test]
async fn it_cleans_when_the_last_one_has_left() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.home.areas().create("Kitchen")?;
    let presence = Presence::start(family()?, house.home.clone())?;
    let sees = |who: &str, seen: Seen| -> Result<(), TestError> {
        Ok(presence.report(&format!("device_tracker.{who}"), seen)?)
    };
    sees("ayse", AT_HOME)?;
    sees("deniz", AT_HOME)?;
    house.until_it_is("zone.home", "2").await?;
    add_rules(&house)?;

    sees("ayse", OUT)?;
    house.until_it_is("person.ayse", "not_home").await?;
    house.until_it_is("zone.home", "1").await?;
    assert_eq!(robot.orders_so_far(), []);
    sees("deniz", OUT)?;
    let control = capability("BasicControlCapability");
    let start = (control.clone(), json!({"action": "start"}));
    assert_eq!(robot.order().await?, start);
    robot
        .becomes(with(&attributes(), status("cleaning")))
        .await?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;

    sees("deniz", AT_HOME)?;
    let home = (control, json!({"action": "home"}));
    assert_eq!(robot.order().await?, home);

    robot
        .becomes(with(&attributes(), trouble("Robot stuck or trapped")))
        .await?;
    house.until_it_is("vacuum.robbie", "error").await?;
    robot.becomes(attributes()).await?;
    let (path, body) = robot.order().await?;
    assert_eq!(path, capability("MapSegmentationCapability"));
    assert_eq!(body["segment_ids"], json!(["16"]));
    assert_eq!(robot.orders_so_far(), []);
    presence.stop().await;
    house.stop().await
}

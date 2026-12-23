// SPDX-License-Identifier: Apache-2.0
//! A rule that a person has written opens the garage.

use crate::node::Setup;
use crate::support::{Changes, Hub, Scratch, TestResult, at, with_key};
use cave_home_automation::rules;
use cave_home_esphome::messages::*;

const RULES: &str = "
- id: coming_home
  alias: The garage opens when the car is in the drive
  triggers:
    - trigger: state
      entity_id: binary_sensor.drive_car
      from: 'off'
      to: 'on'
  actions:
    - action: cover.open_cover
      target:
        entity_id: cover.garage_door
    - action: light.turn_on
      target:
        entity_id: light.garage_lamp
      data:
        brightness: 255
";

#[tokio::test]
async fn a_rule_from_a_file_opens_the_garage() -> TestResult {
    let scratch = Scratch::new()?;
    let car = |state| BinarySensorStateResponse {
        key: 1,
        state,
        ..Default::default()
    };
    let drive = Setup::new("drive", "Drive", "00:00:5E:00:53:24")
        .with(&ListEntitiesBinarySensorResponse {
            key: 1,
            object_id: "car".into(),
            name: "Car".into(),
            ..ListEntitiesBinarySensorResponse::default()
        })
        .being(&car(false))
        .plug_in()
        .await?;
    let key = [7; 32];
    let mut garage = Setup::new("garage-node", "Garage", "00:00:5E:00:53:25")
        .with_key(key)
        .with(&ListEntitiesCoverResponse {
            key: 1,
            object_id: "door".into(),
            name: "Door".into(),
            device_class: "garage".into(),
            supports_position: true,
            ..ListEntitiesCoverResponse::default()
        })
        .with(&ListEntitiesLightResponse {
            key: 2,
            object_id: "lamp".into(),
            name: "Lamp".into(),
            supported_color_modes: vec![3],
            ..ListEntitiesLightResponse::default()
        })
        .being(&CoverStateResponse {
            key: 1,
            ..CoverStateResponse::default()
        })
        .being(&LightStateResponse {
            key: 2,
            ..LightStateResponse::default()
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&drive), with_key(&garage, key)])?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    hub.until_it_is("cover.garage_door", "closed").await?;
    hub.until_it_is("light.garage_lamp", "off").await?;
    hub.until_it_is("binary_sensor.drive_car", "off").await?;
    let mut changes = Changes::of(&hub.home);

    drive.says(&car(true));
    let door = garage.is_told::<CoverCommandRequest>().await?;
    let open = CoverCommandRequest {
        key: 1,
        has_position: true,
        position: 1.0,
        ..CoverCommandRequest::default()
    };
    assert_eq!(door, open);
    let lamp = garage.is_told::<LightCommandRequest>().await?;
    let bright = LightCommandRequest {
        key: 2,
        has_state: true,
        state: true,
        has_brightness: true,
        brightness: 1.0,
        has_color_mode: true,
        color_mode: 3,
        ..LightCommandRequest::default()
    };
    assert_eq!(lamp, bright);
    hub.until_it_is("light.garage_lamp", "on").await?;
    assert_eq!(changes.so_far("cover.garage_door"), ["open"]);

    // The drive has no power for a moment, and the car is still there. Nobody
    // opens the garage once more.
    let (setup, address) = drive.unplug().await?;
    hub.until_it_is("binary_sensor.drive_car", "unavailable")
        .await?;
    let drive = setup.plug_in_at(address).await?;
    hub.until_it_is("binary_sensor.drive_car", "on").await?;
    assert_eq!(garage.commands_left(), 0);
    drop(drive);
    hub.stop().await
}

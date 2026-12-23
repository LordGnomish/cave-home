// SPDX-License-Identifier: Apache-2.0
//! Water that is where it should not be: a sensor of any family says that it is
//! wet, and a valve closes. It is a rule like every other one.

use crate::controller::Controller;
use crate::support::{Hub, TestError, TestResult, until_asked};
use cave_home_automation::rules;
use cave_home_hub::{Attributes, NewEntity};
use serde_json::json;

/// A sensor under the washing machine, of a family that this crate knows
/// nothing about.
fn sensor() -> NewEntity {
    NewEntity {
        platform: "zigbee".to_owned(),
        unique_id: "00124b00000000aa-leak".to_owned(),
        domain: "binary_sensor".to_owned(),
        name: "Laundry floor".to_owned(),
        device: None,
    }
}

fn follow(hub: &Hub, text: &str) -> TestResult {
    let file = rules::from_text(text)
        .map_err(|problems| -> TestError { format!("{problems:?}").into() })?;
    assert_eq!(file.rules.len(), 1);
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wet_floor_closes_the_valve() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(0, 99, 600)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let floor = hub.home.add(sensor(), None)?;
    let looks = || Attributes::from([("device_class".to_owned(), json!("moisture"))]);
    floor.report("off", looks())?;
    follow(
        &hub,
        "\
- alias: Water on the floor
  triggers:
    - trigger: state
      entity_id: binary_sensor.laundry_floor
      to: \"on\"
  actions:
    - action: valve.close_valve
      target:
        entity_id: valve.lawn
",
    )?;
    floor.report("on", looks())?;
    until_asked(&garden, "/cm?sid=0&en=0").await?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// The rain stops what runs, with a service of the garden.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rain_stops_everything() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(0, 1, 600)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    follow(
        &hub,
        "\
- alias: Rain
  triggers:
    - trigger: state
      entity_id: binary_sensor.garden_rain
      to: \"on\"
  actions:
    - action: opensprinkler.stop_all
      target:
        entity_id: switch.garden_watering
",
    )?;
    garden.change(|garden| garden.settings["sn1"] = json!(1));
    until_asked(&garden, "/cv?rsn=1").await?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

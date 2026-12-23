// SPDX-License-Identifier: Apache-2.0
//! A rule a family has written.

use crate::hub::Hub;
use crate::interface::Interface;
use crate::support::{TestResult, within};
use cave_home_automation::rules;
use cave_home_knx::Payload;
use cave_home_knx::dpt::dpt9;
use cave_home_knx::knxip::Transport;
use std::time::Duration;

const HOUSE: &str = r#"
knx:
  sensor:
    - name: "Light outside"
      state_address: "7/0/1"
      type: illuminance
  cover:
    - name: "Living room"
      move_long_address: "3/0/1"
      position_address: "3/3/1"
      position_state_address: "3/2/1"
      travelling_time_down: 0.1
"#;

const RULES: &str = r#"
- alias: "Blinds down at dusk"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.light_outside
      below: 50
  conditions:
    - condition: state
      entity_id: cover.living_room
      state: "open"
  actions:
    - action: cover.set_cover_position
      target:
        entity_id: cover.living_room
      data:
        position: 10
"#;

fn lux(value: f64) -> Result<Payload, cave_home_knx::KnxError> {
    Ok(Payload::Bytes(dpt9::encode(value)?.to_vec()))
}

/// The light sensor on the roof lets the blinds down.
#[tokio::test]
async fn the_blinds_go_down_at_dusk() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("7/0/1", lux(20_000.0)?)?;
    interface.knows("3/2/1", Payload::Bytes(vec![0]))?;
    let hub = Hub::start(&interface, HOUSE).await?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    hub.until("the light and the blinds are known", |hub| {
        hub.state("cover.living_room").as_deref() == Some("open")
            && hub.state("sensor.light_outside").as_deref() == Some("19998.72")
    })
    .await?;
    interface.questions();
    // It gets darker, and then dark.
    for light in [900.0, 60.0, 45.0, 12.0, 3.0] {
        interface.says("7/0/1", lux(light)?)?;
    }
    let command = interface.command().await?;
    assert_eq!(command, ("3/3/1".to_owned(), Payload::Bytes(vec![230])));
    interface.says("3/2/1", Payload::Bytes(vec![230]))?;
    hub.until_it_has("cover.living_room", "current_position", 10.into())
        .await?;
    hub.until_it_is("sensor.light_outside", "3.0").await?;
    // A run is counted when its last step is over, and nothing tells of that.
    let runs = || {
        let rule = hub.home.automations().get("Blinds down at dusk");
        rule.map(|rule| rule.run_count)
    };
    let counted = async {
        while runs() == Some(0) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within("the end of the run", counted).await?;
    assert_eq!(runs(), Some(1));
    hub.stop().await
}

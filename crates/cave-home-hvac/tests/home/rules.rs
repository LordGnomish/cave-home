// SPDX-License-Identifier: Apache-2.0
//! The rules of a household, as they are in its file.

use crate::bridge::HOT_WATER;
use crate::support::{Hub, TestResult};
use crate::vitocal::{Vitocal, winter};
use cave_home_automation::rules;
use cave_home_hub::{Attributes, NewEntity};
use serde_json::json;

const RULES: &str = r#"
- id: sun
  alias: "Hot water when there is much sun"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.sun_to_spare
      above: 2500
  conditions:
    - condition: numeric_state
      entity_id: sensor.heat_pump_hot_water_temperature
      below: 50
  actions:
    - action: heat_pump.extra_heat
      target:
        entity_id: switch.heat_pump_extra_heat
      data:
        duration: "01:30"
        hot_water: 56

- id: clouds
  alias: "The usual again when it is gone"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.sun_to_spare
      below: 200
  actions:
    - action: switch.turn_off
      target:
        entity_id: switch.heat_pump_extra_heat
"#;

#[tokio::test]
async fn a_rule_raises_the_hot_water_when_there_is_much_sun() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    let sun = NewEntity {
        platform: "test".to_owned(),
        unique_id: "sun".to_owned(),
        domain: "sensor".to_owned(),
        name: "Sun to spare".to_owned(),
        device: None,
    };
    let sun = hub.home.add_entity(sun, None)?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is("sensor.heat_pump_hot_water_temperature", "46.2")
        .await?;
    hub.home.report(&sun, "900", Attributes::new())?;
    hub.home.report(&sun, "3100", Attributes::new())?;
    hub.until_it_is(HOT_WATER, "56").await?;
    hub.until_it_is("switch.heat_pump_extra_heat", "on").await?;
    hub.home.report(&sun, "150", Attributes::new())?;
    hub.until_it_is(HOT_WATER, "47").await?;
    assert_eq!(pump.written(), [json!([[396, 56]]), json!([[396, 47]])]);
    hub.stop().await
}

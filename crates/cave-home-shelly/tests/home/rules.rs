// SPDX-License-Identifier: Apache-2.0
//! The rules of a household, as they are in its file.

use crate::classic::Classic;
use crate::modern::{Model, Modern};
use crate::older::washer;
use crate::sleepers::bath;
use crate::support::{Hub, TestResult};
use cave_home_automation::rules;
use serde_json::json;

const RULES: &str = r#"
- id: damp
  alias: "The fan runs while the bath is damp"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.bath_humidity
      above: 65
  actions:
    - action: switch.turn_on
      target:
        entity_id: switch.fan

- id: dry
  alias: "And stops when it is dry"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.bath_humidity
      below: 55
  actions:
    - action: switch.turn_off
      target:
        entity_id: switch.fan

- id: laundry
  alias: "The lamp goes on when the washer is done"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.washer_power
      below: 5
  actions:
    - action: light.turn_on
      target:
        entity_id: light.table
      data:
        brightness_pct: 100
"#;

#[tokio::test]
async fn a_fan_runs_while_it_is_damp() -> TestResult {
    let fan = Model::new("shellyplus1", "SNSW-001X16EU", "00005E005381")
        .called("Fan")
        .having("switch:0", json!({"name": null}), json!({"output": false}));
    let fan = Modern::plug_in(fan).await?;
    let table = Modern::plug_in(crate::lights::dimmer()).await?;
    let mut model = washer();
    model.status["meters"][0]["power"] = json!(2000.0);
    let washer = Classic::plug_in(model).await?;
    let bath = Modern::plug_in(bath()).await?;
    let hub = Hub::with(vec![fan.told()?, table.told()?, washer.told()?])?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    hub.until_it_is("switch.fan", "off").await?;
    hub.until_it_is("light.table", "off").await?;
    hub.until_it_is("sensor.washer_power", "2000.0").await?;
    for (humidity, state, is_on) in [
        (60.0, "off", false),
        (71.0, "on", true),
        (50.0, "off", false),
    ] {
        bath.with(|model| model.status["humidity:0"]["rh"] = json!(humidity));
        let shown = format!("{humidity:.1}");
        let is_told = async { hub.until_it_is("sensor.bath_humidity", &shown).await };
        bath.wakes_up(hub.visitors()?, is_told).await?;
        hub.until_it_is("switch.fan", state).await?;
        assert_eq!(
            fan.with(|model| model.status["switch:0"]["output"].clone()),
            json!(is_on)
        );
    }
    washer.with(|model| {
        model.set("relay_0", "power", json!(0.0));
        model.status["meters"][0]["power"] = json!(0.0);
    });
    washer.tells(hub.changes()?).await?;
    hub.until_it_has("light.table", "brightness", json!(255))
        .await?;
    hub.stop().await
}

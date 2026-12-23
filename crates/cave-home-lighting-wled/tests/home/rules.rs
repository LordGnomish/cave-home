// SPDX-License-Identifier: Apache-2.0
//! The rules of a household, as they are in its file.

use crate::strip::{Strip, kitchen, television};
use crate::support::{Hub, TestResult};
use cave_home_automation::rules;
use cave_home_hub::{Attributes, NewEntity};
use serde_json::json;

const RULES: &str = r#"
- id: evening
  alias: "Candles when it gets dark"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.daylight
      below: 20
  conditions:
    - condition: state
      entity_id: light.television
      state: "on"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.television
      data:
        effect: Candle
        brightness_pct: 20
        transition: 3
    - action: wled.effect
      target:
        entity_id: light.television
      data:
        palette: Woods
        speed: 40
    - action: select.select_option
      target:
        entity_id: select.kitchen_preset
      data:
        option: Dinner

- id: together
  alias: "The kitchen goes off with the television"
  triggers:
    - trigger: state
      entity_id: light.television
      from: "on"
      to: "off"
  actions:
    - action: light.turn_off
      target:
        entity_id: light.kitchen_main
"#;

#[tokio::test]
async fn a_rule_sets_an_effect_in_the_evening() -> TestResult {
    let tv = Strip::plug_in(television()).await?;
    let cupboards = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&tv, &cupboards])?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    let daylight = hub.home.add(
        NewEntity {
            platform: "test".to_owned(),
            unique_id: "daylight".to_owned(),
            domain: "sensor".to_owned(),
            name: "Daylight".to_owned(),
            device: None,
        },
        None,
    )?;
    hub.until_it_is("light.television", "on").await?;
    hub.until_it_is("select.kitchen_preset", "unknown").await?;
    daylight.report("300", Attributes::new())?;
    daylight.report("12", Attributes::new())?;
    hub.until_it_has("light.television", "effect", json!("Candle"))
        .await?;
    assert_eq!(hub.attribute("light.television", "brightness"), json!(51));
    assert_eq!(tv.commands()[0]["tt"], json!(30));
    hub.until_it_is("select.kitchen_preset", "Dinner").await?;
    let palette = hub.state("select.television_color_palette");
    assert_eq!(palette.as_deref(), Some("Woods"));
    assert_eq!(hub.state("number.television_speed").as_deref(), Some("40"));
    // Somebody goes to bed and switches the television off in the app.
    tv.app(|model| model.state["on"] = json!(false));
    hub.until_it_is("light.kitchen_main", "off").await?;
    assert_eq!(
        cupboards.with(|model| model.state["on"].clone()),
        json!(false)
    );
    hub.stop().await
}

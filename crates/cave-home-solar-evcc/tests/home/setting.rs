// SPDX-License-Identifier: Apache-2.0
//! What the home asks of evcc.

use crate::evcc::{Lines, SmallEvcc, home, listen, noon};
use cave_home_automation::rules;
use cave_home_energy::testing::TestResult;
use serde_json::json;

#[tokio::test]
async fn mode_limit_and_current_are_set() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is("select.carport_mode", "off").await?;
    let set = |id: &str, value: f64| json!({ "entity_id": id, "value": value });
    let choose = |option| json!({ "entity_id": "select.garage_mode", "option": option });
    home.call("select.select_option", choose("now")).await?;
    home.until_it_is("select.garage_mode", "now").await?;
    let limit = "number.carport_charge_limit";
    home.call("number.set_value", set(limit, 65.0)).await?;
    home.until_it_is(limit, "65").await?;
    let least = "number.garage_minimum_current";
    home.call("number.set_value", set(least, 8.5)).await?;
    home.until_it_is(least, "8.5").await?;
    // The highest cannot be less than the lowest from now on.
    let most = "number.garage_maximum_current";
    let told = home.refused("number.set_value", set(most, 8.0)).await?;
    assert!(told.contains("takes 8.5 to 64"), "{told}");
    home.call("number.set_value", set(most, 32.0)).await?;
    home.until_it_is(most, "32").await?;
    assert_eq!(
        evcc.orders(),
        [
            "POST /api/loadpoints/1/mode/now",
            "POST /api/loadpoints/2/limitsoc/65",
            "POST /api/loadpoints/1/mincurrent/8.5",
            "POST /api/loadpoints/1/maxcurrent/32",
        ]
    );
    let told = home.refused("select.select_option", choose("pv")).await?;
    assert!(told.contains("takes `off`, `smart`, `now`"), "{told}");
    let half = home.refused("number.set_value", set(limit, 65.5)).await?;
    assert!(half.contains("without a fraction"), "{half}");
    assert_eq!(evcc.orders().len(), 4);
    adapter.stop().await;
    home.call("number.set_value", set(limit, 70.0)).await?;
    assert_eq!(evcc.orders().len(), 4);
    home.stop().await
}

/// The home shows what evcc says, and not what somebody wanted.
#[tokio::test]
async fn an_order_that_is_not_taken_is_an_error() -> TestResult {
    let mut evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is("select.garage_mode", "smart").await?;
    let now = json!({ "entity_id": "select.garage_mode", "option": "now" });
    evcc.refuses(Some(400));
    let told = home.refused("select.select_option", now.clone()).await?;
    assert!(told.contains("it did not take this value"), "{told}");
    evcc.refuses(Some(401));
    let told = home.refused("select.select_option", now.clone()).await?;
    assert!(told.contains("it wants another password"), "{told}");
    assert_eq!(home.state("select.garage_mode").as_deref(), Some("smart"));
    evcc.device.unplug().await;
    let told = home.refused("select.select_option", now).await?;
    assert!(told.contains("check that it has power"), "{told}");
    adapter.stop().await;
    home.stop().await
}

const RULE: &str = r#"
- alias: "Enough for the day"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.garage_car_state_of_charge
      above: 79
  conditions:
    - condition: state
      entity_id: select.garage_mode
      state: "now"
  actions:
    - action: select.select_option
      target:
        entity_id: select.garage_mode
      data:
        option: smart
"#;

#[tokio::test]
async fn a_rule_sets_the_mode() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    evcc.change("loadpoints.0.mode", &json!("now"));
    let home = home()?;
    let file = rules::from_text(RULE).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.home.automations().add(rule.config)?;
    }
    let adapter = listen(&home, &evcc)?;
    home.until_it_is("select.garage_mode", "now").await?;
    home.until_it_is("sensor.garage_car_state_of_charge", "54")
        .await?;
    evcc.change("loadpoints.0.vehicleSoc", &json!(80));
    home.until_it_is("select.garage_mode", "smart").await?;
    assert_eq!(evcc.orders(), ["POST /api/loadpoints/1/mode/smart"]);
    adapter.stop().await;
    home.stop().await
}

/// What the mode `minpv` was in older versions is a setting of its own.
#[tokio::test]
async fn a_car_that_always_gets_a_little() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    let always = "select.garage_always_charge";
    home.until_it_is(always, "off").await?;
    let data = json!({ "entity_id": always, "option": "once" });
    home.call("select.select_option", data).await?;
    home.until_it_is(always, "once").await?;
    assert_eq!(evcc.orders(), ["POST /api/loadpoints/1/alwayscharge/once"]);
    adapter.stop().await;
    home.stop().await
}

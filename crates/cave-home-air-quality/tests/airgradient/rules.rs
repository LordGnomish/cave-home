// SPDX-License-Identifier: Apache-2.0
//! The rule in `docs/devices/air.md` does what the page says. Who tells the family is
//! something else, and only what it is asked for counts here.

use crate::support::{Desk, OLDER, home, indoors, reply, start};
use cave_home_air_quality::airgradient::MonitorConfig;
use cave_home_automation::rules;
use cave_home_automation::service::service_handler;
use cave_home_energy::testing::{TestError, TestResult, within};
use cave_home_hub::{HassError, SupportsResponse};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;

fn of_the_page() -> Result<String, TestError> {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/devices/air.md");
    let page = std::fs::read_to_string(page)?;
    let mut examples = page.split("```yaml\n").skip(1);
    let example = examples.find_map(|rest| rest.split("```\n").next()?.split_once("automation:\n"));
    let (_, rules) = example.ok_or("the page has no rule")?;
    let lines = rules.lines();
    let lines = lines.map(|line| line.strip_prefix("  ").unwrap_or(line));
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

#[tokio::test]
async fn somebody_is_told_to_open_a_window_once() -> TestResult {
    const AIR: &str = "sensor.bedroom_air";
    let desk = Desk::new(OLDER, &indoors(600)).await?;
    let home = home()?;
    let config = MonitorConfig {
        name: Some("Bedroom".to_owned()),
        ..desk.config()?
    };
    let monitor = start(config.clone(), &home)?;
    home.until_it_is(AIR, "good").await?;
    let (sender, mut told) = unbounded_channel::<Value>();
    let handler = service_handler(move |call| {
        let noted = sender.send(call.data);
        async move {
            noted
                .map(|()| None)
                .map_err(|_| HassError::ConfigInvalid("nobody listens".to_owned()))
        }
    });
    let services = home.home.services();
    services.register("notify", "family", handler, None, SupportsResponse::None);
    let file = rules::from_text(&of_the_page()?).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.home.automations().add(rule.config)?;
    }
    desk.says(reply(&indoors(1500)));
    home.until_it_is(AIR, "poor").await?;
    // It has to stay so for a while, and then it is said once.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(told.try_recv().is_err());
    home.clock.pass(Duration::from_secs(301));
    let said = within("the message", told.recv())
        .await?
        .ok_or("it is gone")?;
    let message = said["message"].as_str().unwrap_or_default();
    assert_eq!(message, "Bedroom: Open a window to let in fresh air.");
    desk.says(reply(&indoors(2500)));
    home.until_it_is(AIR, "very_poor").await?;
    home.clock.pass(Duration::from_secs(301));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(told.try_recv().is_err());
    // The monitor was away, and nobody knows what it was meanwhile.
    monitor.stop().await;
    let monitor = start(config, &home)?;
    home.until_it_is(AIR, "very_poor").await?;
    home.clock.pass(Duration::from_secs(301));
    let said = within("the second message", told.recv()).await?;
    let said = said.ok_or("it is gone")?;
    let expected = "Bedroom: Ventilate now and avoid strenuous activity indoors.";
    assert_eq!(said["message"], expected);
    monitor.stop().await;
    home.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! The hub starts again while water runs.

use crate::controller::Controller;
use crate::support::{Hub, TestResult};
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn water_that_runs_ends_by_itself_also_without_the_hub() -> TestResult {
    let garden = Controller::new().await?;
    let mut hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.call(
        "number.set_value",
        "number.lawn_duration",
        json!({ "value": 20 }),
    )
    .await?;
    hub.call("valve.open_valve", "valve.lawn", json!({}))
        .await?;
    hub.until_it_is("valve.lawn", "open").await?;
    hub.stop_adapter().await?;
    assert_eq!(hub.state("valve.lawn").as_deref(), Some("unavailable"));
    hub.stop().await?;
    // Neither the stop nor the next start says anything to the controller: it
    // has the end of the run already.
    garden.change(|garden| garden.later(300));

    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    assert_eq!(hub.attribute("valve.lawn", "minutes_left"), 15);
    let hub = hub.restart().await?;
    hub.until_it_is("valve.lawn", "open").await?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=1&t=1200"]);
    garden.change(|garden| garden.later(900));
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_duration_is_kept_and_a_damaged_file_is_none() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("number.lawn_duration", "10").await?;
    hub.call(
        "number.set_value",
        "number.lawn_duration",
        json!({ "value": 25 }),
    )
    .await?;
    let hub = hub.restart().await?;
    hub.until_it_is("number.lawn_duration", "25").await?;
    hub.until_it_is("number.beds_duration", "10").await?;
    let path = hub.scratch.path().join("opensprinkler.json");
    std::fs::write(path, "{")?;
    let hub = hub.restart().await?;
    hub.until_it_is("number.lawn_duration", "10").await?;
    hub.stop().await
}

/// A programme that was deleted while the hub was not there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_went_meanwhile_is_not_in_the_home() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("switch.program_morning", "on").await?;
    garden.change(|garden| {
        garden.programs.remove(0);
    });
    let hub = hub.restart().await?;
    hub.until_it_is("switch.program_hedge_only", "off").await?;
    hub.until("the other one is gone", |hub| {
        hub.state("switch.program_morning").is_none()
    })
    .await?;
    hub.stop().await
}

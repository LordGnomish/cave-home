// SPDX-License-Identifier: Apache-2.0
//! An awning that comes in when the wind rises, in the words of an
//! `automations.yaml`. It is the rule of `docs/devices/somfy.md`.

use crate::devices::{AWNING, WIND, as_awning, awning, garage_door, motor, wind};
use crate::support::{House, TestError, TestResult};
use cave_home_automation::rules::from_text;
use cave_home_hub::{Attributes, NewEntity, OwnEntity};
use serde_json::json;

const ID: &str = "cover.terrace_awning";

/// The rules that a household finds on the page about Somfy.
fn rules_of_the_page() -> Result<String, TestError> {
    let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let page = std::fs::read_to_string(page.join("../../docs/devices/somfy.md"))?;
    let (_, rest) = page
        .split_once("```yaml\nautomation:\n")
        .ok_or("no rules")?;
    let (rules, _) = rest.split_once("```\n").ok_or("the rules have no end")?;
    Ok(rules.to_owned())
}

/// Follow the rules of the page, with a silence that is `patience` long.
fn follow(house: &House, patience: &str) -> TestResult {
    let rules = rules_of_the_page()?;
    assert!(rules.contains("\"00:05:00\""), "{rules}");
    let rules = rules.replace("\"00:05:00\"", patience);
    let file = from_text(&rules).map_err(|problems| format!("{problems:?}"))?;
    assert_eq!(file.rules.len(), 1);
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    Ok(())
}

#[tokio::test]
async fn the_awning_comes_in_when_the_wind_rises() -> TestResult {
    let house = House::with(vec![awning(), wind(), garage_door()]).await?;
    follow(&house, "\"00:05:00\"")?;
    for speed in [6.0, 9.9] {
        house.tahoma.says(WIND, "core:WindSpeedState", speed);
        house
            .until_state("sensor.roof_wind_speed", &speed.to_string())
            .await?;
    }
    assert_eq!(house.tahoma.orders(), []);
    house.tahoma.says(WIND, "core:WindSpeedState", 12.5);
    house.until_state(ID, "closed").await?;
    // It blows harder, and nothing more is to be done, least of all with the
    // garage door.
    house.tahoma.says(WIND, "core:WindSpeedState", 18);
    house.until_state("sensor.roof_wind_speed", "18").await?;
    house.until_heard().await?;
    let expected = (AWNING.to_owned(), "undeploy".to_owned(), json!([]));
    assert_eq!(house.tahoma.orders(), [expected]);
    house.stop().await
}

/// Somebody wants to sit outside in a storm, or the home starts in one.
#[tokio::test]
async fn an_awning_that_opens_in_the_wind_comes_in_again() -> TestResult {
    let house = House::with(vec![awning(), wind()]).await?;
    house.tahoma.says(WIND, "core:WindSpeedState", 15);
    house.until_state("sensor.roof_wind_speed", "15").await?;
    follow(&house, "\"00:05:00\"")?;
    house.call("cover.close_cover", ID, json!({})).await?;
    house.until_state(ID, "closed").await?;
    house.call("cover.open_cover", ID, json!({})).await?;
    house
        .until("it comes in again", || {
            house.tahoma.commands() == ["undeploy", "deploy", "undeploy"]
        })
        .await?;
    // On a calm day it stays out.
    house.until_state(ID, "closed").await?;
    house.tahoma.says(WIND, "core:WindSpeedState", 3);
    house.until_state("sensor.roof_wind_speed", "3").await?;
    house.call("cover.open_cover", ID, json!({})).await?;
    house.until_state(ID, "open").await?;
    house.until_heard().await?;
    assert_eq!(house.state(ID), "open");
    house.stop().await
}

/// Nobody knows how the wind blows, and it may be a storm.
#[tokio::test]
async fn the_awning_comes_in_when_the_sensor_is_silent() -> TestResult {
    let house = House::with(vec![awning(), wind()]).await?;
    follow(&house, "\"00:00:01\"")?;
    house.tahoma.says(WIND, "core:SensorDefectState", "dead");
    house
        .until_state("sensor.roof_wind_speed", "unavailable")
        .await?;
    // A moment without it is nothing yet.
    assert_eq!(house.tahoma.orders(), []);
    house.until_state(ID, "closed").await?;
    assert_eq!(house.tahoma.commands(), ["undeploy"]);
    house.stop().await
}

/// The box was away while the wind rose. It is seen as soon as it is back.
#[tokio::test]
async fn the_awning_comes_in_when_the_box_is_back_in_a_storm() -> TestResult {
    let mut house = House::with(vec![awning(), wind()]).await?;
    follow(&house, "\"00:05:00\"")?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    house.tahoma.says(WIND, "core:WindSpeedState", 20);
    house.tahoma.comes_back().await?;
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// Such a motor never says where it is, so nobody would notice.
#[tokio::test]
async fn an_awning_on_a_motor_nobody_knows_comes_in_as_well() -> TestResult {
    let label = "Terrace awning";
    let devices = vec![motor("rts://1234-1234-1234/1", label), wind()];
    let house = House::set_up(devices, |config| as_awning(config, label)).await?;
    follow(&house, "\"00:05:00\"")?;
    house.tahoma.says(WIND, "core:WindSpeedState", 14);
    house
        .until("it comes in", || !house.tahoma.orders().is_empty())
        .await?;
    // "Up" is the way in.
    assert_eq!(house.tahoma.commands(), ["up"]);
    house.stop().await
}

/// The box was away in a storm, and the wind is measured by somebody else. Such
/// a motor never says where it is, and is `unknown` when it is back.
#[tokio::test]
async fn an_awning_that_says_nothing_comes_in_when_the_box_is_back() -> TestResult {
    let label = "Terrace awning";
    let devices = vec![motor("rts://1234-1234-1234/1", label)];
    let mut house = House::set_up(devices, |config| as_awning(config, label)).await?;
    let station = station(&house)?;
    follow(&house, "\"00:05:00\"")?;
    station.report("4", Attributes::new())?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    station.report("14", Attributes::new())?;
    house.tahoma.comes_back().await?;
    house
        .until("it comes in", || !house.tahoma.orders().is_empty())
        .await?;
    assert_eq!(house.tahoma.commands(), ["up"]);
    house.stop().await
}

/// The wind sensor of somebody else.
fn station(house: &House) -> Result<OwnEntity, TestError> {
    let station = NewEntity {
        platform: "test".to_owned(),
        unique_id: "station".to_owned(),
        domain: "sensor".to_owned(),
        name: "Roof wind speed".to_owned(),
        device: None,
    };
    Ok(house.home.add(station, None)?)
}

/// Any other sensor of the home will do.
#[tokio::test]
async fn the_wind_can_be_that_of_another_sensor() -> TestResult {
    let mut other = wind();
    other["label"] = json!("Unused");
    let house = House::with(vec![awning(), other]).await?;
    let station = station(&house)?;
    follow(&house, "\"00:05:00\"")?;
    station.report("4", Attributes::new())?;
    station.report("14", Attributes::new())?;
    house.until_state(ID, "closed").await?;
    house.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! An awning that comes in when the wind rises, in the words of an
//! `automations.yaml`. It is the rule of `docs/devices/somfy.md`.

use crate::devices::{AWNING, WIND, as_awning, awning, garage_door, motor, wind};
use crate::support::{House, TestError, TestResult, config, quick, started_home_in, within};
use crate::tahoma::Obeys;
use cave_home_automation::Context;
use cave_home_automation::event_bus::EventOrigin;
use cave_home_automation::rules::from_text;
use cave_home_cover::somfy::{Somfy, SomfyStatus};
use cave_home_hub::{Attributes, NewEntity, OwnEntity};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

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

const MOTOR: &str = "rts://1234-1234-1234/1";
const LABEL: &str = "Terrace awning";

/// A home with an awning on a motor that knows only up and down, a wind sensor
/// and the rule.
async fn with_an_old_motor() -> Result<House, TestError> {
    let devices = vec![motor(MOTOR, LABEL), wind()];
    let house = House::set_up(devices, |config| as_awning(config, LABEL)).await?;
    follow(&house, "\"00:05:00\"")?;
    Ok(house)
}

/// A gust, and the awning comes in with "up".
async fn a_gust_brings_it_in(house: House) -> TestResult {
    house.until_state(ID, "unknown").await?;
    house.tahoma.says(WIND, "core:WindSpeedState", 20);
    house
        .until("it comes in", || !house.tahoma.orders().is_empty())
        .await?;
    house.until_heard().await?;
    let expected = (MOTOR.to_owned(), "up".to_owned(), json!([]));
    assert_eq!(house.tahoma.orders(), [expected]);
    house.stop().await
}

/// A box that has started anew can have another name for a motor for a while.
#[tokio::test]
async fn an_awning_with_another_name_for_a_while_comes_in() -> TestResult {
    let mut house = with_an_old_motor().await?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    house.tahoma.has(vec![motor(MOTOR, "RTS 1"), wind()]);
    house.tahoma.comes_back().await?;
    a_gust_brings_it_in(house).await
}

/// Everything in the house was without power, the home as well. The box has
/// these devices then, and the home looks again after `settle`.
async fn both_start_anew(
    house: House,
    devices: Vec<Value>,
    settle: Duration,
) -> Result<House, TestError> {
    let House {
        tahoma,
        home,
        somfy,
        folder,
    } = house;
    within(somfy.stop()).await?;
    within(home.stop()).await??;
    tahoma.has(devices);
    let mut settings = config(&tahoma, &folder, quick())?;
    settings.pace.settle = settle;
    as_awning(&mut settings, LABEL);
    let home = started_home_in(&folder).await?;
    let somfy = Somfy::start(&settings, &home)?;
    let house = House {
        tahoma,
        home,
        somfy,
        folder,
    };
    follow(&house, "\"00:05:00\"")?;
    house.until_it_is(SomfyStatus::Connected).await?;
    Ok(house)
}

#[tokio::test]
async fn a_home_that_starts_anew_knows_which_motor_was_meant() -> TestResult {
    let devices = vec![motor(MOTOR, "RTS 1"), wind()];
    let hour = Duration::from_secs(3600);
    let house = both_start_anew(with_an_old_motor().await?, devices, hour).await?;
    a_gust_brings_it_in(house).await
}

/// It blows already, and the box does not say yet what the motor can do. It is
/// not available until then, and the rule finds something that it can move.
#[tokio::test]
async fn a_motor_that_can_do_nothing_yet_is_not_available() -> TestResult {
    let storm = || {
        let mut storm = wind();
        storm["states"][0]["value"] = json!(20);
        storm
    };
    let mut bare = motor(MOTOR, "RTS 1");
    bare["definition"]["commands"] = json!([]);
    // The commands are there when somebody looks for the second time, or later.
    for looks in [0, 3] {
        let (house, devices) = (with_an_old_motor().await?, vec![bare.clone(), storm()]);
        let house = both_start_anew(house, devices, Duration::from_millis(300)).await?;
        house.until_state("sensor.roof_wind_speed", "20").await?;
        let before = house.tahoma.asked("setup");
        house
            .until("it was looked at", || {
                house.tahoma.asked("setup") >= before + looks
            })
            .await?;
        // That it can be reached does not help.
        let event = json!({ "name": "DeviceAvailableEvent", "deviceURL": MOTOR });
        house.tahoma.happens(&event);
        house.until_heard().await?;
        assert_eq!(house.state(ID), "unavailable");
        assert_eq!(house.tahoma.orders(), []);
        house.tahoma.has(vec![motor(MOTOR, "RTS 1"), storm()]);
        house
            .until("it comes in", || !house.tahoma.orders().is_empty())
            .await?;
        assert_eq!(house.tahoma.commands(), ["up"]);
        house.stop().await?;
    }
    Ok(())
}

/// Such a motor says only that it opens, and only while it does.
#[tokio::test]
async fn an_awning_that_says_nothing_and_opens_in_the_wind_comes_in_again() -> TestResult {
    let house = with_an_old_motor().await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.tahoma.says(WIND, "core:WindSpeedState", 20);
    house.until_state(ID, "closing").await?;
    house.tahoma.arrives();
    house.until_state(ID, "unknown").await?;
    house.call("cover.open_cover", ID, json!({})).await?;
    house
        .until("it comes in again", || {
            house.tahoma.commands() == ["up", "down", "up"]
        })
        .await?;
    house.stop().await
}

/// The rule still waits for the first word about its own order.
#[tokio::test]
async fn an_awning_that_somebody_opens_right_after_the_gust_comes_in_again() -> TestResult {
    let house = House::with(vec![awning(), wind()]).await?;
    follow(&house, "\"00:05:00\"")?;
    house
        .tahoma
        .behave(|manners| manners.obeys = Obeys::Nothing);
    house.tahoma.says(WIND, "core:WindSpeedState", 20);
    house
        .until("it comes in", || house.tahoma.orders().len() == 1)
        .await?;
    house.tahoma.says(AWNING, "core:OpenClosedState", "closed");
    house.tahoma.says(AWNING, "core:DeploymentState", 0);
    house
        .until("it is in", || {
            house.attribute(ID, "current_position") == json!(0)
        })
        .await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::AtOnce);
    house.call("cover.open_cover", ID, json!({})).await?;
    house
        .until("it comes in again", || {
            house.tahoma.commands() == ["undeploy", "deploy", "undeploy"]
        })
        .await?;
    house.stop().await
}

/// At first it does not say either what the motor can do.
#[tokio::test]
async fn a_motor_that_comes_back_without_its_commands_keeps_them() -> TestResult {
    let mut house = with_an_old_motor().await?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    let bare = json!({ "deviceURL": MOTOR, "label": "RTS 1", "definition": { "commands": [] } });
    house.tahoma.has(vec![bare, wind()]);
    house.tahoma.comes_back().await?;
    a_gust_brings_it_in(house).await
}

/// Something is in its way. It is not pushed against that again and again, and
/// is not forgotten either.
#[tokio::test]
async fn an_awning_that_cannot_come_in_is_tried_again_after_a_while() -> TestResult {
    let house = House::with(vec![awning(), wind()]).await?;
    follow(&house, "\"00:00:01\"")?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.tahoma.says(WIND, "core:WindSpeedState", 20);
    house.until_state(ID, "closing").await?;
    house.tahoma.fails("OBSTACLE");
    house.until_state(ID, "open").await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(house.tahoma.commands(), ["undeploy"]);
    house.until_state(ID, "closing").await?;
    assert_eq!(house.tahoma.commands(), ["undeploy", "undeploy"]);
    house.tahoma.arrives();
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// The wind is there already, and so is the awning: nothing changes.
#[tokio::test]
async fn an_awning_that_is_out_when_the_home_starts_in_the_wind_comes_in() -> TestResult {
    let mut storm = wind();
    storm["states"][0]["value"] = json!(20);
    let house = House::with(vec![awning(), storm]).await?;
    house.until_state("sensor.roof_wind_speed", "20").await?;
    follow(&house, "\"00:05:00\"")?;
    assert_eq!(house.tahoma.orders(), []);
    // The home says so when it has started.
    house.home.bus().fire_parts(
        "homeassistant_start",
        json!({}),
        EventOrigin::Local,
        Context::new(),
    );
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// The box was away in a storm, and the wind is measured by somebody else. Such
/// a motor never says where it is, and is `unknown` when it is back.
#[tokio::test]
async fn an_awning_that_says_nothing_comes_in_when_the_box_is_back() -> TestResult {
    let devices = vec![motor(MOTOR, LABEL)];
    let mut house = House::set_up(devices, |config| as_awning(config, LABEL)).await?;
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

/// When the wind is known again, the awning is there already, so that a rule
/// finds it.
#[tokio::test]
async fn what_moves_is_there_before_what_measures() -> TestResult {
    let mut devices = vec![motor(MOTOR, LABEL), wind()];
    for number in 10..30 {
        let url = format!("io://1234-1234-1234/{number}");
        let mut one = wind();
        (one["deviceURL"], one["label"]) = (json!(url), json!(format!("Wind {number}")));
        devices.push(one);
    }
    let mut house = House::with(devices).await?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let _listening = house.home.bus().async_listen_dyn(
        "state_changed",
        Arc::new(move |event| {
            let _ = tell.send(event.data["entity_id"].clone());
        }),
    );
    house.tahoma.comes_back().await?;
    let first = within(told.recv()).await?;
    assert_eq!(first, Some(json!(ID)));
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

/// Two motors can have one name, and after a start of the box one can have it
/// before the other.
#[tokio::test]
async fn two_awnings_with_one_name_stay_awnings() -> TestResult {
    let other = "rts://1234-1234-1234/2";
    let devices = vec![motor(MOTOR, LABEL), motor(other, LABEL)];
    let mut house = House::set_up(devices, |config| as_awning(config, LABEL)).await?;
    house.tahoma.goes_away().await;
    house.until_state(ID, "unavailable").await?;
    let devices = vec![motor(MOTOR, "RTS 1"), motor(other, LABEL)];
    house.tahoma.has(devices);
    house.tahoma.comes_back().await?;
    house.until_state(ID, "unknown").await?;
    let looks = house.tahoma.asked("setup");
    let event = json!({ "name": "DeviceUpdatedEvent" });
    house.tahoma.happens(&event);
    house
        .until("it was looked at", || house.tahoma.asked("setup") > looks)
        .await?;
    house.until_heard().await?;
    for id in [ID, "cover.terrace_awning_2"] {
        assert_eq!(house.attribute(id, "device_class"), json!("awning"), "{id}");
    }
    house.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! The end, in every order.

use crate::console::Fault;
use crate::house::{House, config, things};
use crate::support::{TestResult, call, state, until_it_is, within};
use cave_home_unifi::home::{StartError, Unifi, UnifiConfig};
use serde_json::json;
use std::time::{Duration, Instant};

const LOCK: &str = "lock.street_door";

#[tokio::test]
async fn after_the_stop_nothing_is_asked_and_nothing_can_be_done() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let (home, mind) = (house.home.clone(), house.console.mind.clone());
    within("the stop", house.unifi.stop()).await?;
    for id in ["device_tracker.mira_s_phone", "camera.front_door", LOCK] {
        assert_eq!(state(&home, id).as_deref(), Some("unavailable"), "{id}");
    }
    let asked = mind.asked("/").len();
    assert!(!home.services().has_service("lock", "unlock"));
    assert!(!home.services().has_service("select", "select_option"));
    // The home leaves out what is not available.
    call(&home, "switch.turn_off", "switch.kestrel_guests", json!({})).await?;
    assert_eq!(mind.asked("/").len(), asked);
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn it_can_be_started_again_in_the_same_home() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    house.unifi.stop().await;
    let unifi = Unifi::start(config(&house.scratch, &house.console), &house.home)?;
    let house = House { unifi, ..house };
    house.is_ready().await?;
    call(&house.home, "lock.unlock", LOCK, json!({})).await?;
    until_it_is(&house.home, LOCK, "unlocked").await?;
    house.stop().await
}

#[tokio::test]
async fn the_home_may_stop_first() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    house.home.stop().await?;
    house
        .console
        .mind
        .door("door-1", &json!({"lock": "unlocked"}));
    within("the stop", house.unifi.stop()).await?;
    house.console.stop().await?;
    Ok(())
}

/// Somebody has begun to open a door, and the console does not answer.
#[tokio::test]
async fn what_is_on_its_way_ends_with_the_stop() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let (home, mind) = (house.home.clone(), house.console.mind.clone());
    let unlock = "/api/v1/developer/doors/door-1";
    mind.fails(unlock, Some(Fault::Silence));
    let opening = home.clone();
    let opening = tokio::spawn(async move { call(&opening, "lock.unlock", LOCK, json!({})).await });
    mind.is_asked(unlock, 1).await?;
    let begun = Instant::now();
    within("the stop", house.unifi.stop()).await?;
    // It would have waited ten seconds for the answer.
    assert!(begun.elapsed() < Duration::from_secs(5));
    let answer = within("the answer", opening).await??;
    let answer = answer.err().ok_or("it was opened")?.to_string();
    assert!(!answer.is_empty());
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn one_that_is_dropped_ends_as_well() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    drop(house.unifi);
    until_it_is(&house.home, LOCK, "unavailable").await?;
    house.home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

/// The names and the ids are those of the first start.
#[tokio::test]
async fn names_and_ids_survive_a_restart_of_the_hub() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    house.home.entities().rename(LOCK, Some("Main entrance"))?;
    let before = crate::support::ids(&house.home);
    let settings: UnifiConfig = config(&house.scratch, &house.console);
    house.unifi.stop().await;
    house.home.stop().await?;
    let home = house.scratch.home()?;
    let unifi = Unifi::start(settings, &home)?;
    until_it_is(&home, LOCK, "locked").await?;
    until_it_is(&home, "device_tracker.edda_s_tablet", "home").await?;
    until_it_is(&home, "camera.yard", "idle").await?;
    assert_eq!(crate::support::ids(&home), before);
    let shown = crate::support::shown(&home, LOCK);
    assert_eq!(shown["friendly_name"], "Main entrance");
    unifi.stop().await;
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn an_address_that_is_none_is_said() -> TestResult {
    let house = House::with(things(), |_| {}).await?;
    let mut settings = config(&house.scratch, &house.console);
    settings.address = "https://192.0.2.1/".to_owned();
    let refused = Unifi::start(settings, &house.home);
    assert!(
        matches!(refused, Err(StartError::Address(_))),
        "{refused:?}"
    );
    house.stop().await
}

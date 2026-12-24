// SPDX-License-Identifier: Apache-2.0
//! Other settings while the home runs.

use crate::support::{Rig, TOWER, TestError, TestResult, family, has_run, square, within};
use cave_home_automation::place::Place;
use cave_home_hub::Command;
use cave_home_presence::{Person, Phone, PresenceConfig, PresenceError, Seen, Zone};
use serde_json::Value;
use time::OffsetDateTime;
use time::macros::datetime;

const ISTANBUL: (OffsetDateTime, &str) = (datetime!(2021-06-01 9:00 +3), "Europe/Istanbul");
const PHONE: &str = "device_tracker.ayse_phone";

/// The lamp hears of everybody who comes and of the last one who leaves.
const RULES: &str = "
- id: empty
  triggers: { trigger: numeric_state, entity_id: zone.home, below: 1 }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
- id: comes
  triggers:
    - { trigger: state, entity_id: person.ayse, to: home }
    - { trigger: zone, entity_id: person.ayse, zone: zone.home }
  actions: { action: light.turn_on, target: { entity_id: light.lamp } }
";

fn settings() -> Result<PresenceConfig, TestError> {
    Ok(PresenceConfig {
        place: Some(square()?),
        zones: vec![Zone::new("Tower", 41.0256, 28.9741, 150.0)?],
        ..family()
    })
}

/// Somebody moves in, a zone is new and the home itself a little further on the
/// map. Nobody has come or gone.
#[tokio::test]
async fn new_settings_send_nobody_away() -> TestResult {
    let mut rig = Rig::new(ISTANBUL, settings()?, RULES)?;
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }));
    has_run(&rig.home, "comes", 1).await?;

    let mut config = settings()?;
    config.place = Some(Place::new(41.05, 28.99, 40.0)?);
    config.zones.push(Zone::new("Office", 41.1, 29.0, 100.0)?);
    config.phones.push(Phone::new("cem_phone", "Cem's phone"));
    config.people.push(Person {
        id: "cem".to_owned(),
        name: "Cem".to_owned(),
        devices: vec!["device_tracker.cem_phone".to_owned()],
        is_followed: true,
    });
    rig.presence.change(config)?;
    assert_eq!(rig.state("person.ayse"), "home");
    assert_eq!(rig.state("zone.home"), "1");
    assert_eq!(rig.attribute("person.ayse", "latitude"), 41.05);
    assert_eq!(rig.attribute("zone.home", "latitude"), 41.05);
    assert_eq!(rig.state("zone.office"), "unknown", "Cem may be there");
    let place = rig.home.clock().place().map(|place| place.latitude());
    assert_eq!(place, Some(41.05));
    rig.presence
        .report("device_tracker.cem_phone", Seen::OnNetwork)?;
    assert_eq!(rig.state("zone.home"), "2");
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    has_run(&rig.home, "comes", 1).await?;
    has_run(&rig.home, "empty", 0).await?;
    rig.stop().await
}

/// What is not in the new settings is gone, and who is not followed in them is
/// forgotten.
#[tokio::test]
async fn new_settings_with_less_in_them() -> TestResult {
    let rig = Rig::new(ISTANBUL, settings()?, "")?;
    rig.presence.report(PHONE, TOWER)?;
    rig.presence.report("person.ayse", TOWER)?;
    rig.presence.report("person.deniz", Seen::OnNetwork)?;
    let mut config = settings()?;
    config.place = None;
    config.zones.clear();
    config.people[0].is_followed = false;
    config.people.pop();
    rig.presence.change(config)?;
    assert_eq!(rig.state("person.ayse"), "unknown");
    assert_eq!(rig.attribute("person.ayse", "latitude"), Value::Null);
    assert_eq!(rig.state(PHONE), "unavailable");
    assert_eq!(rig.state("person.deniz"), "none");
    assert_eq!(rig.state("zone.tower"), "none");
    assert_eq!(rig.state("zone.home"), "unknown");
    assert_eq!(rig.state("sun.sun"), "unavailable");
    assert!(rig.home.clock().place().is_none());

    rig.presence.change(settings()?)?;
    assert_eq!(rig.state("person.ayse"), "unknown", "they were forgotten");
    assert_eq!(rig.state(PHONE), "unknown");
    assert_eq!(rig.state("sun.sun"), "above_horizon");
    assert_eq!(rig.state("zone.tower"), "unknown");
    rig.stop().await
}

/// Everybody is away, and somebody moves in who is not followed. The house was
/// empty before, and has not become it once more.
#[tokio::test]
async fn somebody_new_who_is_not_followed() -> TestResult {
    let mut rig = Rig::new(ISTANBUL, settings()?, RULES)?;
    rig.presence.report(PHONE, TOWER)?;
    rig.presence.report("person.deniz", TOWER)?;
    assert!(within(rig.asked.recv()).await?.is_some());
    has_run(&rig.home, "empty", 1).await?;
    let mut config = settings()?;
    config.people.push(Person {
        id: "cem".to_owned(),
        name: "Cem".to_owned(),
        devices: Vec::new(),
        is_followed: false,
    });
    rig.presence.change(config)?;
    assert_eq!(rig.state("zone.home"), "0");
    assert_eq!(rig.attribute("zone.home", "persons_unknown"), 1);
    has_run(&rig.home, "empty", 1).await?;
    rig.stop().await
}

/// Ayşe is away, and Deniz, who was not seen yet, has another id from now on.
/// Nobody knows at any moment of it that the house is empty.
#[tokio::test]
async fn another_id_for_somebody_who_was_not_seen() -> TestResult {
    let mut rig = Rig::new(ISTANBUL, settings()?, RULES)?;
    rig.presence.report(PHONE, TOWER)?;
    assert_eq!(rig.state("zone.home"), "unknown");
    let mut config = settings()?;
    config.people[1].id = "deniz_2".to_owned();
    rig.presence.change(config)?;
    assert_eq!(rig.state("person.deniz"), "none");
    assert_eq!(rig.state("zone.home"), "unknown");
    has_run(&rig.home, "empty", 0).await?;
    // It is counted again after that.
    rig.presence.report("person.deniz_2", TOWER)?;
    assert_eq!(rig.state("zone.home"), "0");
    assert!(within(rig.asked.recv()).await?.is_some());
    has_run(&rig.home, "empty", 1).await?;
    rig.stop().await
}

/// A phone that may sleep longer from now on does so already.
#[tokio::test]
async fn another_time_to_sleep() -> TestResult {
    let rig = Rig::new(ISTANBUL, settings()?, "")?;
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    rig.presence.report("person.deniz", Seen::OnNetwork)?;
    let mut config = settings()?;
    config.phones[0].consider_home = crate::support::minutes(60);
    rig.presence.change(config)?;
    rig.hands.pass(crate::support::minutes(10));
    rig.until("person.deniz", "not_home").await?;
    assert_eq!(rig.state("person.ayse"), "home");
    rig.stop().await
}

/// Whoever is gone stays gone, however long their phone may sleep from now on:
/// that counts from the next time it is seen.
#[tokio::test]
async fn nobody_comes_back_with_another_time_to_sleep() -> TestResult {
    let rig = Rig::new(ISTANBUL, settings()?, "")?;
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    rig.hands.pass(crate::support::minutes(30));
    rig.until("person.ayse", "not_home").await?;
    let mut config = settings()?;
    config.phones[0].consider_home = crate::support::minutes(60);
    rig.presence.change(config)?;
    assert_eq!(rig.state("person.ayse"), "not_home");
    assert_eq!(rig.state("zone.home"), "unknown", "Deniz was not seen yet");
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    rig.presence.report("person.deniz", Seen::OnNetwork)?;
    rig.hands.pass(crate::support::minutes(50));
    rig.until("person.deniz", "not_home").await?;
    assert_eq!(rig.state("person.ayse"), "home");
    rig.stop().await
}

/// Another name for a phone that is there, and nothing else about it changes.
#[tokio::test]
async fn another_name_for_a_phone() -> TestResult {
    let rig = Rig::new(ISTANBUL, settings()?, "")?;
    rig.presence.report(PHONE, TOWER)?;
    let mut config = settings()?;
    config.phones[0].name = "The new phone".to_owned();
    rig.presence.change(config)?;
    assert_eq!(rig.attribute(PHONE, "friendly_name"), "The new phone");
    assert_eq!(rig.state(PHONE), "Tower");
    assert_eq!(rig.attribute(PHONE, "latitude"), 41.0256);
    rig.stop().await
}

/// Somebody has taken the sun out of the home. The settings change all the same.
#[tokio::test]
async fn a_home_without_its_sun() -> TestResult {
    let rig = Rig::new(ISTANBUL, settings()?, "")?;
    rig.home.remove_entity("sun.sun")?;
    let mut config = settings()?;
    config.place = None;
    config.people.pop();
    rig.presence.change(config)?;
    assert_eq!(rig.state("person.deniz"), "none");
    assert_eq!(rig.attribute("zone.home", "latitude"), Value::Null);
    rig.stop().await
}

/// Settings that make no sense change nothing, and after a stop none do.
#[tokio::test]
async fn settings_that_are_not_taken() -> TestResult {
    let rig = Rig::new(ISTANBUL, settings()?, "")?;
    rig.presence.report(PHONE, TOWER)?;
    let mut config = settings()?;
    config.radius = -1.0;
    config.people.clear();
    assert_eq!(rig.presence.change(config), Err(PresenceError::HomeRadius));
    assert_eq!(rig.state("person.ayse"), "Tower");
    rig.presence.stop().await;
    assert_eq!(
        rig.presence.change(settings()?),
        Err(PresenceError::Stopped)
    );
    rig.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! A connection that is lost, and an access point that starts again.

use crate::house::{KITCHEN, UUID, device, dimmer, serial};
use crate::point::{AccessPoint, Line};
use crate::support::{Changes, House, TestResult, quick, within};
use cave_home_freeathome::{FreeAtHomeStatus, Pace};
use cave_home_hub::NewEntity;
use serde_json::{Value, json};
use std::time::Duration;

/// Everything that has changed in the meantime is there afterwards.
#[tokio::test]
async fn an_access_point_that_starts_again() -> TestResult {
    let mut house = House::start().await?;
    house.point.goes_away().await;
    house
        .until_state("light.kitchen_ceiling", "unavailable")
        .await?;
    assert_eq!(house.free_at_home.status(), FreeAtHomeStatus::Away);
    let why = house
        .call("switch.turn_on", "switch.bath_fan", Value::Null)
        .await;
    // Something that is not available is left out, as everywhere in the home.
    why?;
    house.point.is_silently("Kitchen ceiling", 256, "0")?;
    house.point.is_silently("Bedroom shutter", 289, "0")?;
    house.point.comes_back().await?;
    house.until_state("light.kitchen_ceiling", "off").await?;
    house.until_state("cover.bedroom_shutter", "open").await?;
    assert_eq!(house.free_at_home.status(), FreeAtHomeStatus::Connected);
    house.point.says("Kitchen ceiling", 256, "1")?;
    house.until_state("light.kitchen_ceiling", "on").await?;
    house
        .call("switch.turn_on", "switch.bath_fan", Value::Null)
        .await?;
    house.until_state("switch.bath_fan", "on").await?;
    house.stop().await
}

/// A connection that is made again at once is nobody's business.
#[tokio::test]
async fn a_short_interruption_is_not_seen() -> TestResult {
    let pace = Pace {
        first_pause: Duration::from_millis(1500),
        longest_pause: Duration::from_secs(3),
        ..quick()
    };
    let mut house = House::with(AccessPoint::start().await?, pace).await?;
    let changes = Changes::of(&house.home, "light.reading_lamp");
    house.point.comes_back().await?;
    house
        .until("the connection is made again", || {
            house.point.listeners() == 1 && house.point.looks() == 2
        })
        .await?;
    house.until_heard().await?;
    assert_eq!(changes.so_far(), Vec::<String>::new());
    house.stop().await
}

/// What is said while the answer is on its way is newer than the answer.
#[tokio::test]
async fn nothing_is_missed_while_the_answer_is_on_its_way() -> TestResult {
    let point = AccessPoint::start().await?;
    point.behave(|manners| manners.slow = Duration::from_millis(400));
    let folder = crate::support::Scratch::new()?;
    let data_dir = folder.path().to_owned();
    let home = cave_home_hub::Home::start(cave_home_hub::HomeConfig { data_dir })?;
    let changes = Changes::of(&home, "light.kitchen_ceiling");
    let config = crate::support::config(&point, folder.path(), quick());
    let free_at_home = cave_home_freeathome::FreeAtHome::start(&config, &home)?;
    let waiting = async {
        while point.looks() == 0 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    within(waiting).await?;
    point.says("Kitchen ceiling", 256, "0")?;
    let house = House {
        point,
        home,
        free_at_home,
        folder,
    };
    house.until_state("light.kitchen_ceiling", "off").await?;
    // It was never shown as it was before.
    let shown = changes.so_far();
    assert!(!shown.contains(&"on".to_owned()), "{shown:?}");

    // The same when somebody looks later.
    let looks = house.point.looks();
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    house
        .until("somebody looks", || house.point.looks() > looks)
        .await?;
    house.point.says("Bath fan", 256, "1")?;
    house.until_state("switch.bath_fan", "on").await?;
    let changes = Changes::of(&house.home, "switch.bath_fan");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(changes.so_far(), Vec::<String>::new());
    house.stop().await
}

/// An access point without power says nothing, not even goodbye.
#[tokio::test]
async fn silence_is_noticed() -> TestResult {
    let pace = Pace {
        ping: Duration::from_millis(100),
        ..quick()
    };
    let house = House::with(AccessPoint::start().await?, pace).await?;
    // Quiet is not dead: it answers when it is asked.
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(house.point.looks(), 1);
    house.point.behave(|manners| manners.line = Line::Deaf);
    house.point.says("Bath fan", 256, "1")?;
    house
        .until("the connection is made again", || house.point.looks() >= 2)
        .await?;
    house.until_state("switch.bath_fan", "on").await?;
    house.stop().await
}

/// It is tried again and again, and not without a pause.
#[tokio::test]
async fn the_pauses_grow() -> TestResult {
    let pace = Pace {
        first_pause: Duration::from_millis(100),
        longest_pause: Duration::from_secs(60),
        ..quick()
    };
    let house = House::with(AccessPoint::start().await?, pace).await?;
    house
        .point
        .behave(|manners| manners.configuration = Some((502, String::new())));
    let before = house.point.looks();
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    // After 0.1, 0.2, 0.4, 0.8 and 1.6 seconds.
    let looks = house.point.looks() - before;
    assert!((3..=6).contains(&looks), "{looks}");
    house.stop().await
}

/// What is announced while the answer is on its way may not be in it.
#[tokio::test]
async fn what_is_announced_at_the_start_is_looked_at() -> TestResult {
    let mut known = crate::house::house();
    let asleep = &mut known[UUID]["devices"][serial(3)];
    asleep["unresponsive"] = json!(true);
    let point = AccessPoint::with(known).await?;
    point.behave(|manners| manners.slow = Duration::from_millis(400));
    let folder = crate::support::Scratch::new()?;
    let data_dir = folder.path().to_owned();
    let home = cave_home_hub::Home::start(cave_home_hub::HomeConfig { data_dir })?;
    let config = crate::support::config(
        &point,
        folder.path(),
        Pace {
            patience: Duration::from_secs(3600),
            ..quick()
        },
    );
    let unique_id = format!("{}_ch0000", serial(8));
    let known_before = home.add(
        NewEntity {
            platform: "freeathome".to_owned(),
            unique_id,
            domain: "climate".to_owned(),
            name: "Known before".to_owned(),
            device: None,
        },
        None,
    )?;
    let known_before = known_before.id().ok_or("no id")?;
    let free_at_home = cave_home_freeathome::FreeAtHome::start(&config, &home)?;
    let house = House {
        point,
        home,
        free_at_home,
        folder,
    };
    house
        .until("somebody asks", || house.point.looks() == 1)
        .await?;
    let lamp = device(
        "Pantry",
        vec![dimmer("0012", "Pantry lamp", KITCHEN, "1", "100")],
    );
    house.point.changes(|house| {
        house["devices"][serial(40)] = lamp;
        house["devices"][serial(3)]["unresponsive"] = json!(false);
        if let Some(devices) = house["devices"].as_object_mut() {
            devices.remove(&serial(8));
        }
        json!({
            "devicesAdded": [serial(40)], "devicesRemoved": [serial(8)],
            "devices": { serial(3): {} },
        })
    });
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house.until_state("light.pantry_lamp", "on").await?;
    house.until_state("light.reading_lamp", "on").await?;
    // What the home knew from before and is gone, is gone.
    assert!(house.home.entities().get(&known_before).is_none());
    house.stop().await
}

/// A long pause is no short interruption: the home says that nobody is there.
#[tokio::test]
async fn a_long_pause_is_seen() -> TestResult {
    let pace = Pace {
        first_pause: Duration::from_secs(6),
        ..Pace::default()
    };
    let mut house = House::with(AccessPoint::start().await?, pace).await?;
    house.point.comes_back().await?;
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    assert_eq!(house.point.looks(), 1);
    assert_eq!(house.state("light.kitchen_ceiling"), "unavailable");
    house.until_state("light.kitchen_ceiling", "on").await?;
    house.stop().await
}

/// After a connection that has lasted, the pauses begin anew.
#[tokio::test]
async fn a_connection_that_has_lasted_was_a_good_one() -> TestResult {
    let pace = Pace {
        first_pause: Duration::from_millis(50),
        longest_pause: Duration::from_millis(1600),
        ..quick()
    };
    let mut house = House::with(AccessPoint::start().await?, pace).await?;
    let mut last = Duration::ZERO;
    for number in 2..=7 {
        if number == 7 {
            tokio::time::sleep(Duration::from_millis(1700)).await;
        }
        let started = std::time::Instant::now();
        house.point.comes_back().await?;
        house
            .until("the connection is made again", || {
                house.point.looks() == number && house.point.listeners() == 1
            })
            .await?;
        house.until_heard().await?;
        last = started.elapsed();
    }
    // The sixth pause in a row would be 1.6 seconds.
    assert!(last < Duration::from_secs(1), "{last:?}");
    house.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! The end, in every order.

use crate::support::{Changes, House, TestResult, quick, within};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_freeathome::{FreeAtHome, FreeAtHomeStatus};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[tokio::test]
async fn after_a_stop_nothing_happens_any_more() -> TestResult {
    let house = House::start().await?;
    assert!(house.home.services().has_service("cover", "open_cover"));
    let shared = &house.home;
    let changes = Changes::of(shared, "light.kitchen_ceiling");
    within(house.free_at_home.stop()).await?;
    assert!(
        shared
            .states()
            .is_state("light.kitchen_ceiling", "unavailable")
    );
    assert!(!shared.services().has_service("cover", "open_cover"));
    assert!(shared.services().has_service("light", "turn_on"));
    let requests = house.point.signed().len();
    house.point.says("Kitchen ceiling", 256, "0")?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(house.point.signed().len(), requests);
    assert_eq!(changes.so_far(), ["unavailable"]);
    within(house.home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn it_can_be_started_again() -> TestResult {
    let mut house = House::start().await?;
    house.free_at_home.stop().await;
    let config = crate::support::config(&house.point, house.folder.path(), quick());
    house.free_at_home = FreeAtHome::start(&config, &house.home)?;
    house.until_state("light.kitchen_ceiling", "on").await?;
    house
        .call("cover.close_cover", "cover.kitchen_blind", Value::Null)
        .await?;
    house.stop().await
}

#[tokio::test]
async fn it_ends_when_the_home_stops_first() -> TestResult {
    let house = House::start().await?;
    within(house.home.stop()).await??;
    house.point.says("Kitchen ceiling", 256, "0")?;
    house.until_it_is(FreeAtHomeStatus::Stopped).await?;
    within(house.free_at_home.stop()).await?;
    Ok(())
}

/// A service of somebody else stays as it is, during and after.
#[tokio::test]
async fn services_of_others_are_left_alone() -> TestResult {
    let mut house = House::start().await?;
    house.free_at_home.stop().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    house.home.services().register(
        "cover",
        "open_cover",
        service_handler(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            async { Ok(None) }
        }),
        None,
        SupportsResponse::None,
    );
    let config = crate::support::config(&house.point, house.folder.path(), quick());
    house.free_at_home = FreeAtHome::start(&config, &house.home)?;
    house.until_state("cover.kitchen_blind", "open").await?;
    house
        .call("cover.open_cover", "cover.kitchen_blind", Value::Null)
        .await?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(house.point.written(), []);
    house.free_at_home.stop().await;
    assert!(house.home.services().has_service("cover", "open_cover"));
    assert!(!house.home.services().has_service("cover", "close_cover"));
    within(house.home.stop()).await??;
    Ok(())
}

/// Nobody has stopped it: it is only gone.
#[tokio::test]
async fn it_ends_when_it_is_dropped() -> TestResult {
    let house = House::start().await?;
    drop(house.free_at_home);
    let waiting = async {
        while house.point.listeners() > 0 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    within(waiting).await?;
    assert!(!house.home.services().has_service("lock", "unlock"));
    // The lamps are as they were, and nobody asks them for anything.
    let data = json!({ "entity_id": "switch.bath_fan" });
    let services = house.home.services();
    let asked = services.call("switch", "turn_on", Some(data), None, false);
    assert!(within(asked).await?.is_err());
    assert_eq!(house.point.written(), []);
    within(house.home.stop()).await??;
    Ok(())
}

/// In the middle of a command and of a look.
#[tokio::test]
async fn it_ends_in_the_middle_of_everything() -> TestResult {
    let house = House::start().await?;
    house.point.behave(|manners| {
        manners.slow = Duration::from_secs(30);
        manners.slow_command = Duration::from_secs(30);
    });
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    let looks = house.point.looks();
    house
        .until("somebody looks", || house.point.looks() > looks)
        .await?;
    let services = house.home.services().clone();
    let calling = tokio::spawn(async move {
        let data = json!({ "entity_id": "switch.bath_fan" });
        services
            .call("switch", "turn_on", Some(data), None, false)
            .await
    });
    house
        .until("the command is there", || !house.point.written().is_empty())
        .await?;
    let started = std::time::Instant::now();
    house.stop().await?;
    assert!(started.elapsed() < Duration::from_secs(8));
    calling.abort();
    Ok(())
}

/// The numbers of a connection for whoever watches the hub.
#[tokio::test]
async fn the_connection_is_counted() -> TestResult {
    let house = House::start().await?;
    house.point.says("Kitchen ceiling", 256, "0")?;
    house.until_state("light.kitchen_ceiling", "off").await?;
    let text = house.free_at_home.metrics();
    assert!(text.contains("freeathome_connected 1"), "{text}");
    assert!(
        text.contains("freeathome_device_state_changes_total 1"),
        "{text}"
    );
    assert!(text.contains("freeathome_api_requests_total 1"), "{text}");
    house.stop().await
}

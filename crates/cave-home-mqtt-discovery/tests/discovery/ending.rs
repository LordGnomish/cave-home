// SPDX-License-Identifier: Apache-2.0
//! The end, in every order.

use crate::support::{Hub, Scratch, TestResult, plug_in, within};
use cave_home_mqtt_discovery::MqttDiscovery;
use serde_json::json;

#[tokio::test]
async fn after_the_stop_the_devices_are_not_available() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    lamp.listen("homeassistant/status").await?;
    assert_eq!(lamp.hear().await?.1, "online");
    hub.stop_listening().await?;
    assert_eq!(lamp.hear().await?.1, "offline");
    assert_eq!(
        hub.state("light.hall_reading").as_deref(),
        Some("unavailable")
    );
    // Nobody takes an order any more.
    let data = json!({ "entity_id": "light.hall_reading" });
    hub.call("light.turn_on", data).await?;
    // The name at the broker is free again.
    hub.listen().await?;
    hub.until_it_is("light.hall_reading", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn the_home_can_stop_first() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let lamp = plug_in(&hub, "reading").await?;
    within("the stop of the home", hub.home.stop()).await??;
    lamp.say("reading/state", json!({ "state": "ON" })).await?;
    hub.stop_listening().await?;
    within("the stop of the broker", hub.server.stop()).await
}

#[tokio::test]
async fn the_broker_can_stop_first() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    drop(plug_in(&hub, "reading").await?);
    within("the stop of the broker", hub.server.stop()).await?;
    hub.until_it_is("light.hall_reading", "unavailable").await?;
    let data = json!({ "entity_id": "light.hall_reading" });
    // The home does not ask what is not available.
    hub.call("light.turn_on", data).await?;
    // It has ended by itself, and has not failed.
    let adapter = hub.adapter.as_mut().ok_or("no adapter")?;
    assert!(!within("the end", adapter.ended()).await?);
    assert!(!within("the end", adapter.ended()).await?);
    hub.stop_listening().await?;
    within("the stop of the home", hub.home.stop()).await??;
    Ok(())
}

/// A program that only drops it: it ends all the same.
#[tokio::test]
async fn it_can_be_dropped() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    drop(plug_in(&hub, "reading").await?);
    drop(hub.adapter.take());
    hub.until_it_is("light.hall_reading", "unavailable").await?;
    within("the stop of the home", hub.home.stop()).await??;
    within("the stop of the broker", hub.server.stop()).await
}

#[tokio::test]
async fn it_does_not_start_when_the_broker_has_ended() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let client = hub.server.local_client("discovery").await?;
    within("the stop of the broker", hub.server.stop()).await?;
    let started = MqttDiscovery::start(client, hub.home.clone()).await;
    assert!(started.is_err());
    within("the stop of the home", hub.home.stop()).await??;
    Ok(())
}

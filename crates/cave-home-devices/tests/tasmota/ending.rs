// SPDX-License-Identifier: Apache-2.0
//! The end, in every order: nothing of the adapter runs any more, and the home
//! shows that nobody speaks for its devices.

use crate::device::{lamp, light, wall_switch};
use crate::support::{Hub, Scratch, TestResult, broker, within};
use cave_home_devices::tasmota::Tasmota;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClientError};
use futures::future::join_all;
use serde_json::json;
use std::sync::Arc;

const LAMP: &str = "switch.reading_lamp";

/// Wait until nobody listens to devices any more.
async fn until_nobody_listens(hub: &Hub) -> TestResult {
    let neighbour = hub.server.local_client("neighbour").await?;
    let publisher = neighbour.publisher();
    within("the end of the adapter", async {
        // Not a message of a device, so nobody takes notice of it.
        while publisher.publish("tele/x/y", "", QoS::AtMostOnce).await? == Accepted::ForSubscribers
        {
            tokio::task::yield_now().await;
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn after_the_stop_nothing_is_left_and_the_lamps_are_unavailable() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    let _switch = wall_switch().plug_in(&hub).await?;
    let known = [LAMP, "switch.sofa", "switch.table"];
    hub.until_it_is(LAMP, "off").await?;
    hub.until_it_is("switch.sofa", "on").await?;
    hub.until_it_is("switch.table", "off").await?;
    hub.stop_listening().await?;
    // At once, not some time later.
    for id in known {
        assert_eq!(hub.state(id).as_deref(), Some("unavailable"), "{id}");
    }
    assert_eq!(hub.ids(), known);
    // Its name at the broker is free, so its client is gone.
    let client = hub.server.local_client("tasmota").await?;
    drop(client);
    lamp.press(0)?;

    // Another one takes over in the same home.
    hub.listen().await?;
    hub.until_it_is(LAMP, "on").await?;
    hub.until_it_is("switch.sofa", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn nothing_holds_the_home_after_the_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    hub.stop_listening().await?;
    let bus = Arc::downgrade(hub.home.bus());
    hub.stop().await?;
    assert!(bus.upgrade().is_none(), "something still holds the home");
    Ok(())
}

#[tokio::test]
async fn the_adapter_ends_with_the_broker() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    within("the stop of the broker", hub.server.stop()).await?;
    // Before anybody stops the adapter.
    hub.until_it_is(LAMP, "unavailable").await?;
    hub.stop_listening().await?;
    hub.stop().await
}

#[tokio::test]
async fn the_adapter_ends_with_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    within("the stop of the home", hub.home.stop()).await??;
    // Nobody wants to hear that.
    lamp.press(0)?;
    until_nobody_listens(&hub).await?;
    assert_eq!(
        hub.state(LAMP).as_deref(),
        Some("off"),
        "as it was known last"
    );
    hub.stop_listening().await?;
    hub.stop().await
}

#[tokio::test]
async fn an_adapter_in_a_home_that_has_stopped_can_be_stopped() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    within("the stop of the home", hub.home.stop()).await??;
    hub.stop_listening().await?;
    hub.stop().await
}

#[tokio::test]
async fn an_adapter_that_nobody_holds_ends() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    drop(hub.adapter.take());
    hub.until_it_is(LAMP, "unavailable").await?;
    until_nobody_listens(&hub).await?;
    hub.stop().await
}

#[tokio::test]
async fn there_is_nothing_to_listen_to_at_a_broker_that_has_stopped() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::without_adapter(&scratch, broker()).await?;
    let client = hub.server.local_client("tasmota").await?;
    within("the stop of the broker", hub.server.stop()).await?;
    let started = Tasmota::start(client, hub.home.clone()).await;
    assert_eq!(started.err(), Some(LocalClientError::Closed));
    hub.stop().await
}

/// Whoever wants something of a lamp at that moment gets an answer, whatever
/// it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_in_the_middle_of_everything_leaves_nobody_waiting() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let lamp = light(&json!({ "Dimmer": 40 })).plug_in(&hub).await?;
    let id = "light.reading_lamp";
    hub.until_it_is(id, "off").await?;
    let adapter = hub.adapter.take().ok_or("no adapter")?;
    let calls = join_all((1..=50).map(|brightness| {
        let data = json!({ "brightness": brightness });
        hub.call("light.turn_on", id, data)
    }));
    let much = async {
        for _ in 0..200 {
            lamp.press(0)?;
            tokio::task::yield_now().await;
        }
        TestResult::Ok(())
    };
    let stop = async {
        lamp.reports()?;
        within("the stop of the adapter", adapter.stop()).await
    };
    let (answers, pressed, stopped) = tokio::join!(calls, much, stop);
    pressed?;
    stopped?;
    let not_there = "light.reading_lamp: the device cannot be reached: ";
    for answer in answers {
        if let Err(error) = answer {
            assert!(error.to_string().starts_with(not_there), "{error}");
        }
    }
    assert_eq!(hub.state(id).as_deref(), Some("unavailable"));
    // Nobody is asked any more.
    hub.call("light.turn_on", id, json!({})).await?;
    hub.stop().await
}

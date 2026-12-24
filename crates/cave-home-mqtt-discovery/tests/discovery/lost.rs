// SPDX-License-Identifier: Apache-2.0
//! Messages that got lost because the hub was too slow for them.

use crate::support::{Hub, Scratch, TestError, TestResult, lamp, place, plug_in};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// A hub whose broker keeps only so many messages for the adapter.
async fn small_hub(scratch: &Scratch) -> Result<Hub, TestError> {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let server = Server::new(Broker::new(BrokerConfig::default(), auth));
    let server = server.with_max_queued_bytes(16 * 1024);
    Hub::start_on(scratch, Arc::new(server)).await
}

/// The test has one thread. While it speaks the adapter does not listen, and
/// the broker keeps only so many messages for it.
#[tokio::test(start_paused = true)]
async fn what_was_lost_is_asked_for_once_more() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = small_hub(&scratch).await?;
    let mut device = hub.device("house").await?;
    device.listen("homeassistant/status").await?;
    assert_eq!(device.hear().await?.1, "online");
    let names: Vec<String> = (0..200).map(|number| format!("lamp{number}")).collect();
    for name in &names {
        device.say_for_later(&place(name), lamp(name)).await?;
        device
            .say_for_later(&format!("{name}/there"), "online")
            .await?;
        device
            .say_for_later(&format!("{name}/state"), json!({ "state": "ON" }))
            .await?;
    }
    // Many of them fit into the queue only a part at a time.
    hub.until("some are there", |hub| !hub.ids().is_empty())
        .await?;
    // The devices are told that they may speak again.
    assert_eq!(device.hear().await?.1, "online");
    for name in &names {
        device.say_for_later(&place(name), "").await?;
    }
    for name in names.iter().take(5) {
        device.say_for_later(&place(name), lamp(name)).await?;
    }
    hub.until("the last word counts", |hub| {
        names
            .iter()
            .take(5)
            .all(|name| hub.state(&format!("light.hall_{name}")).as_deref() == Some("on"))
    })
    .await?;
    hub.stop().await
}

/// A hub that loses something all the time does not ask all the time.
#[tokio::test(start_paused = true)]
async fn each_time_it_waits_longer() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = small_hub(&scratch).await?;
    let mut device = hub.device("house").await?;
    device.listen("homeassistant/status").await?;
    assert_eq!(device.hear().await?.1, "online");
    for seconds in [1, 2, 4, 8] {
        let since = Instant::now();
        for number in 0..200 {
            let name = format!("lamp{number}");
            device.say(&place(&name), lamp(&name)).await?;
        }
        assert_eq!(device.hear().await?.1, "online");
        let time = since.elapsed();
        let expected = Duration::from_secs(seconds);
        assert!(time >= expected, "{time:?} and not {expected:?}");
        assert!(time < expected + Duration::from_millis(500), "{time:?}");
    }
    // A long time later it is the first time again.
    tokio::time::sleep(Duration::from_secs(3700)).await;
    let since = Instant::now();
    for number in 0..200 {
        let name = format!("lamp{number}");
        device.say(&place(&name), lamp(&name)).await?;
    }
    assert_eq!(device.hear().await?.1, "online");
    let time = since.elapsed();
    assert!(time < Duration::from_millis(1500), "{time:?}");
    hub.stop().await
}

#[tokio::test(start_paused = true)]
async fn nothing_is_asked_for_again_when_nothing_was_lost() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut device = hub.device("house").await?;
    device.listen("homeassistant/status").await?;
    assert_eq!(device.hear().await?.1, "online");
    drop(plug_in(&hub, "reading").await?);
    tokio::time::sleep(Duration::from_secs(3600)).await;
    hub.stop().await?;
    assert_eq!(device.hear().await?.1, "offline");
    Ok(())
}

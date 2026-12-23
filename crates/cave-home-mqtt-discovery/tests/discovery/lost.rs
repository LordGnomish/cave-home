// SPDX-License-Identifier: Apache-2.0
//! Messages that got lost because the hub was too slow for them.

use crate::support::{Hub, Scratch, TestResult, lamp, place};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use serde_json::json;
use std::sync::Arc;

/// The test has one thread. While it speaks the adapter does not listen, and
/// the broker keeps only so many messages for it.
#[tokio::test(start_paused = true)]
async fn what_was_lost_is_asked_for_once_more() -> TestResult {
    let scratch = Scratch::new()?;
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let server = Server::new(Broker::new(BrokerConfig::default(), auth));
    let server = server.with_max_queued_bytes(16 * 1024);
    let hub = Hub::start_on(&scratch, Arc::new(server)).await?;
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
            .all(|name| hub.state(&format!("light.{name}")).as_deref() == Some("on"))
    })
    .await?;
    hub.stop().await
}

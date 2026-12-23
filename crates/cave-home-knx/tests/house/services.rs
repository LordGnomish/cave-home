// SPDX-License-Identifier: Apache-2.0
//! The services for blinds, side by side with somebody else who has some.

use crate::hub::{Hub, config};
use crate::interface::Interface;
use crate::support::{TestError, TestResult};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_hub::Home;
use cave_home_knx::Payload;
use cave_home_knx::home::Knx;
use cave_home_knx::knxip::Transport;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const BLIND: &str = "cover: {name: Blind, move_long_address: 3/0/1}";
const DOWN: Payload = Payload::Small(1);

/// Another adapter with a service of the same name. It takes a `speed`.
fn neighbour(home: &Home) -> UnboundedReceiver<Value> {
    let (sender, asked) = unbounded_channel();
    home.services().register(
        "cover",
        "close_cover",
        service_handler(move |call| {
            let _ = sender.send(call.data);
            async { Ok(None) }
        }),
        Some(Arc::new(|data| Ok(data.clone()))),
        SupportsResponse::None,
    );
    asked
}

/// A hub with a neighbour that was there first.
async fn two_adapters() -> Result<(Interface, Hub, UnboundedReceiver<Value>), TestError> {
    let interface = Interface::start(Transport::Udp).await?;
    let mut hub = Hub::start(&interface, "").await?;
    if let Some(knx) = hub.knx.take() {
        knx.stop().await;
    }
    let asked = neighbour(&hub.home);
    let config = config(interface.way(), BLIND)?;
    hub.knx = Some(Knx::start(config, hub.home.clone())?);
    hub.until("the blind", |hub| {
        hub.state("cover.blind").as_deref() == Some("unknown")
    })
    .await?;
    Ok((interface, hub, asked))
}

#[tokio::test]
async fn what_is_not_on_the_bus_is_passed_on() -> TestResult {
    let (interface, hub, mut asked) = two_adapters().await?;
    let down = ("3/0/1".to_owned(), DOWN);
    // One of each.
    hub.call("cover.close_cover", "cover.blind, cover.other", json!({}))
        .await?;
    assert_eq!(interface.command().await?, down);
    let other = json!({ "entity_id": ["cover.other"] });
    assert_eq!(asked.recv().await, Some(other));
    // Everything there is.
    hub.call("cover.close_cover", "all", json!({})).await?;
    assert_eq!(interface.command().await?, down);
    assert_eq!(asked.recv().await, Some(json!({ "entity_id": "all" })));
    // The other one knows best what it takes.
    let quick = json!({ "speed": 2 });
    hub.call("cover.close_cover", "cover.other", quick.clone())
        .await?;
    assert_eq!(
        asked.recv().await.map(|data| data["speed"].clone()),
        Some(json!(2))
    );
    let refusal = hub.refusal("cover.close_cover", "cover.blind", quick);
    assert!(refusal.await?.contains("does not take `speed`"));
    assert!(asked.try_recv().is_err());
    hub.stop().await
}

#[tokio::test]
async fn the_other_one_has_its_service_back_at_the_end() -> TestResult {
    let (_interface, mut hub, mut asked) = two_adapters().await?;
    let knx = hub.knx.take().ok_or("no adapter")?;
    knx.stop().await;
    assert!(!hub.home.services().has_service("cover", "open_cover"));
    hub.call("cover.close_cover", "cover.blind", json!({ "speed": 1 }))
        .await?;
    assert_eq!(
        asked.recv().await,
        Some(json!({ "entity_id": "cover.blind", "speed": 1 }))
    );
    hub.stop().await
}

/// Somebody who came later keeps what is theirs.
#[tokio::test]
async fn a_service_of_somebody_who_came_later_stays() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let mut hub = Hub::start(&interface, BLIND).await?;
    let mut asked = neighbour(&hub.home);
    let knx = hub.knx.take().ok_or("no adapter")?;
    knx.stop().await;
    hub.call("cover.close_cover", "cover.other", json!({}))
        .await?;
    assert!(asked.recv().await.is_some());
    hub.stop().await
}

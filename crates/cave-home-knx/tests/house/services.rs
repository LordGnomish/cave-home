// SPDX-License-Identifier: Apache-2.0
//! The services for thermostats, side by side with somebody else who has some.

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

const ROOM: &str = "climate: {name: Room, temperature_address: 6/0/1, \
                    target_temperature_state_address: 6/0/2, on_off_address: 6/0/3}";
const ON: Payload = Payload::Small(1);

/// Another adapter with a service of the same name. It takes a `speed`.
fn neighbour(home: &Home) -> UnboundedReceiver<Value> {
    let (sender, asked) = unbounded_channel();
    home.services().register(
        "climate",
        "turn_on",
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
    let config = config(interface.way(), ROOM)?;
    hub.knx = Some(Knx::start(config, hub.home.clone())?);
    hub.until("the room", |hub| {
        hub.state("climate.room").as_deref() == Some("unknown")
    })
    .await?;
    Ok((interface, hub, asked))
}

#[tokio::test]
async fn what_is_not_on_the_bus_is_passed_on() -> TestResult {
    let (interface, hub, mut asked) = two_adapters().await?;
    let on = ("6/0/3".to_owned(), ON);
    // One of each.
    hub.call("climate.turn_on", "climate.room, climate.other", json!({}))
        .await?;
    assert_eq!(interface.command().await?, on);
    let other = json!({ "entity_id": ["climate.other"] });
    assert_eq!(asked.recv().await, Some(other));
    // Everything there is.
    hub.call("climate.turn_on", "all", json!({})).await?;
    assert_eq!(interface.command().await?, on);
    assert_eq!(asked.recv().await, Some(json!({ "entity_id": "all" })));
    // The other one knows best what it takes.
    let quick = json!({ "speed": 2 });
    hub.call("climate.turn_on", "climate.other", quick.clone())
        .await?;
    assert_eq!(
        asked.recv().await.map(|data| data["speed"].clone()),
        Some(json!(2))
    );
    let refusal = hub.refusal("climate.turn_on", "climate.room", quick);
    assert!(refusal.await?.contains("does not take `speed`"));
    assert!(asked.try_recv().is_err());
    hub.stop().await
}

#[tokio::test]
async fn the_other_one_has_its_service_back_at_the_end() -> TestResult {
    let (_interface, mut hub, mut asked) = two_adapters().await?;
    let knx = hub.knx.take().ok_or("no adapter")?;
    knx.stop().await;
    assert!(!hub.home.services().has_service("climate", "turn_off"));
    hub.call("climate.turn_on", "climate.room", json!({ "speed": 1 }))
        .await?;
    assert_eq!(
        asked.recv().await,
        Some(json!({ "entity_id": "climate.room", "speed": 1 }))
    );
    hub.stop().await
}

/// Somebody who came later keeps what is theirs.
#[tokio::test]
async fn a_service_of_somebody_who_came_later_stays() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let mut hub = Hub::start(&interface, ROOM).await?;
    let mut asked = neighbour(&hub.home);
    let knx = hub.knx.take().ok_or("no adapter")?;
    knx.stop().await;
    hub.call("climate.turn_on", "climate.other", json!({}))
        .await?;
    assert!(asked.recv().await.is_some());
    hub.stop().await
}

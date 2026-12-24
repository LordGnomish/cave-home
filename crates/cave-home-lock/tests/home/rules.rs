// SPDX-License-Identifier: Apache-2.0
//! Rules a family has written.

use crate::lock::Lock;
use crate::support::{FRONT_DOOR, Hub, Scratch, TestError, TestResult, within};
use cave_home_automation::service::ServiceFuture;
use cave_home_automation::{ServiceCall, rules};
use cave_home_hub::{SupportsResponse, TestClock};
use serde_json::{Value, json};
use std::future::ready;
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const RULES: &str = r#"
- alias: "Good night"
  triggers:
    - trigger: time
      at: "22:00:00"
  conditions:
    - condition: state
      entity_id: lock.front_door
      state: "unlocked"
  actions:
    - action: lock.lock
      target:
        entity_id: lock.front_door

- alias: "The door is open"
  triggers:
    - trigger: state
      entity_id: binary_sensor.front_door
      to: "on"
      for:
        minutes: 5
  actions:
    - action: notify.family
      data:
        message: "The front door is open"
"#;

/// Have the home follow the rules, and hear what it writes to the family.
fn follow(hub: &Hub) -> Result<UnboundedReceiver<Value>, TestError> {
    let (sender, messages) = unbounded_channel();
    let write = move |call: ServiceCall| -> ServiceFuture {
        let _ = sender.send(call.data["message"].clone());
        Box::pin(ready(Ok(None)))
    };
    let services = hub.home.services();
    services.register(
        "notify",
        "family",
        Arc::new(write),
        None,
        SupportsResponse::None,
    );
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    Ok(messages)
}

#[tokio::test]
async fn the_door_is_locked_at_ten() -> TestResult {
    let scratch = Scratch::new()?;
    let hands = TestClock::at(datetime!(2026-12-23 21:59 UTC));
    let hub = Hub::at(&scratch, &hands).await?;
    let _messages = follow(&hub)?;
    let mut lock = Lock::at(&hub).await?;
    lock.moves(&[3]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    hands.pass(Duration::from_secs(60));
    assert_eq!(lock.is_told().await?, "2");
    lock.moves(&[4, 1]).await?;
    lock.tells("commandResponse", "0").await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    hub.stop().await
}

#[tokio::test]
async fn somebody_hears_when_the_door_stays_open() -> TestResult {
    let scratch = Scratch::new()?;
    let hands = TestClock::at(datetime!(2026-12-23 12:00 UTC));
    let hub = Hub::at(&scratch, &hands).await?;
    let mut messages = follow(&hub)?;
    let mut lock = Lock::at(&hub).await?;
    // Somebody goes out, and closes the door.
    lock.says("doorsensorState", "3").await?;
    hub.until_it_is("binary_sensor.front_door", "on").await?;
    hands.pass(Duration::from_secs(60));
    lock.says("doorsensorState", "2").await?;
    hub.until_it_is("binary_sensor.front_door", "off").await?;
    lock.says("doorsensorState", "3").await?;
    hub.until_it_is("binary_sensor.front_door", "on").await?;
    hands.pass(Duration::from_secs(4 * 60 + 30));
    assert!(messages.try_recv().is_err(), "it was closed in between");
    hands.pass(Duration::from_secs(60));
    let message = within("a message", messages.recv()).await?;
    assert_eq!(message, Some(json!("The front door is open")));
    hub.stop().await
}

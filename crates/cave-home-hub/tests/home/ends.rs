// SPDX-License-Identifier: Apache-2.0
//! What a person takes back: a rule that is turned off, replaced or removed
//! does not go on with what it was doing.

use crate::support::{Scratch, TestError, TestResult, entity, has_run, next_step, notes, within};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_hub::{Attributes, AutomationConfig, Command, HassError, Home, TestClock};
use serde_json::{Value, json};
use std::time::Duration;
use time::macros::datetime;
use tokio::sync::mpsc::UnboundedReceiver;

const ON: Command = Command::TurnOn { brightness: None };
const OFF: Command = Command::TurnOff;

const MINUTE: Duration = Duration::from_secs(60);

/// When somebody passes the sensor, the home does `actions`.
fn hall(actions: &Value) -> Result<AutomationConfig, serde_json::Error> {
    serde_json::from_value(json!({
        "id": "hall",
        "triggers": [{ "platform": "state", "entity_id": "binary_sensor.motion", "to": "on" }],
        "actions": actions,
    }))
}

/// The step that calls `service` of `light` for the lamp.
fn lamp(service: &str) -> Value {
    let data = json!({ "entity_id": "light.lamp" });
    json!({ "action": "service", "domain": "light", "service": service, "data": data })
}

/// The lamp goes on, and off again after five minutes.
fn five_minutes() -> Value {
    json!([
        lamp("turn_on"),
        { "action": "delay", "milliseconds": 300_000 },
        lamp("turn_off"),
    ])
}

/// A home with the sensor, the lamp and the rule `hall` with `actions`.
fn home_with(
    scratch: &Scratch,
    actions: &Value,
) -> Result<(Home, TestClock, UnboundedReceiver<Command>), TestError> {
    let hands = TestClock::at(datetime!(2021-06-01 21:00 UTC));
    let home = Home::prepare(scratch.config())?
        .with_clock(hands.clock())
        .start();
    let (control, asked) = notes();
    home.add_entity(entity("light", "1", "Lamp"), control)?;
    home.add_entity(entity("binary_sensor", "2", "Motion"), None)?;
    home.automations().add(hall(actions)?)?;
    Ok((home, hands, asked))
}

/// Somebody passes the sensor.
fn pass(home: &Home) -> TestResult {
    home.report("binary_sensor.motion", "off", Attributes::new())?;
    home.report("binary_sensor.motion", "on", Attributes::new())?;
    Ok(())
}

#[tokio::test]
async fn a_rule_that_is_turned_off_stops_in_the_middle() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, hands, mut asked) = home_with(&scratch, &five_minutes())?;
    pass(&home)?;
    assert_eq!(within(asked.recv()).await?, Some(ON));
    next_step(&home).await?;
    assert!(home.automations().set_enabled("hall", false));
    hands.pass(10 * MINUTE);
    next_step(&home).await?;
    // Turned on again it is free, and begins with its first step.
    assert!(home.automations().set_enabled("hall", true));
    pass(&home)?;
    assert_eq!(within(asked.recv()).await?, Some(ON));
    next_step(&home).await?;
    hands.pass(10 * MINUTE);
    assert_eq!(within(asked.recv()).await?, Some(OFF));
    has_run(&home, "hall", 1).await?;
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

#[tokio::test]
async fn a_rule_that_is_replaced_or_removed_stops_in_the_middle() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, hands, mut asked) = home_with(&scratch, &five_minutes())?;
    pass(&home)?;
    assert_eq!(within(asked.recv()).await?, Some(ON));
    next_step(&home).await?;
    home.automations().add(hall(&five_minutes())?)?;
    hands.pass(10 * MINUTE);
    next_step(&home).await?;
    has_run(&home, "hall", 0).await?;

    pass(&home)?;
    assert_eq!(within(asked.recv()).await?, Some(ON));
    next_step(&home).await?;
    assert!(home.automations().remove("hall"));
    hands.pass(10 * MINUTE);
    next_step(&home).await?;
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// A rule for one evening: its first step turns it off. It ends there, and is
/// free as soon as somebody turns it on again.
#[tokio::test]
async fn a_rule_that_turns_itself_off_ends_there() -> TestResult {
    let scratch = Scratch::new()?;
    let turn_off = json!({
        "action": "service", "domain": "automation", "service": "turn_off", "data": {},
    });
    let (home, _hands, mut asked) = home_with(&scratch, &json!([turn_off, lamp("turn_on")]))?;
    let its_home = home.clone();
    let handler = service_handler(move |_call| {
        let is_there = its_home.automations().set_enabled("hall", false);
        async move {
            let nobody = || HassError::msg("there is no rule `hall`");
            is_there.then_some(None).ok_or_else(nobody)
        }
    });
    let services = home.services();
    services.register(
        "automation",
        "turn_off",
        handler,
        None,
        SupportsResponse::None,
    );
    for _ in 0..3 {
        pass(&home)?;
        next_step(&home).await?;
        let hall = home.automations().get("hall").ok_or("the rule is there")?;
        assert!(!hall.enabled, "it has begun");
        assert!(home.automations().set_enabled("hall", true));
    }
    home.stop().await?;
    // It holds the home.
    home.services().remove("automation", "turn_off");
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

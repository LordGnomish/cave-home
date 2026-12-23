// SPDX-License-Identifier: Apache-2.0
//! What a trigger for a state takes for a change.

use std::sync::{Arc, Mutex};

use cave_home_automation::automation::{Action, AutomationHandle, Trigger};
use serde_json::json;

use crate::support::{Call, Home, NOTHING, TestResult, becomes_on, call, rule};

/// With `from` or `to` a trigger waits for another state; a new attribute is
/// none (described at <https://www.home-assistant.io/triggers/state/>). The
/// contact of the cellar door says that it is still on, with a battery that
/// has got weaker, and a person gives it another name: the lamp is switched
/// once.
#[tokio::test]
async fn a_sensor_that_is_still_on_switches_nothing() -> TestResult {
    let mut home = Home::with(&["light.toggle"])?;
    home.add(rule(
        "cellar",
        vec![becomes_on("binary_sensor.cellar_door")],
        vec![],
        vec![Action::Service {
            domain: "light".into(),
            service: "toggle".into(),
            data: json!({"entity_id": "light.cellar"}),
        }],
    ))?;
    let door = |state: &str, battery: u32, name: &str| {
        let attributes = [("battery", json!(battery)), ("friendly_name", json!(name))];
        home.set_with("binary_sensor.cellar_door", state, &attributes)
    };
    door("off", 71, "Door")?;
    door("on", 71, "Door")?;
    door("on", 70, "Door")?;
    door("on", 70, "Door to the cellar")?;
    let once = [Call {
        action: "light.toggle".into(),
        data: json!({"entity_id": "light.cellar"}),
    }];
    assert_eq!(home.calls().await, once);
    home.set("binary_sensor.cellar_door", "off")?;
    home.set("binary_sensor.cellar_door", "on")?;
    assert_eq!(home.calls().await, once, "it was opened again");
    Ok(())
}

/// The same for a trigger that names only the state it leaves.
#[tokio::test]
async fn a_state_that_stays_has_not_been_left() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    let no_longer_on = Trigger::State {
        entity_id: "light.workbench".into(),
        from: Some("on".into()),
        to: None,
    };
    home.add(rule(
        "out",
        vec![no_longer_on],
        vec![],
        vec![call("notify", "me")],
    ))?;
    home.set("light.workbench", "on")?;
    home.set_with("light.workbench", "on", &[("brightness", json!(150))])?;
    assert_eq!(home.called().await, NOTHING);
    home.set("light.workbench", "off")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// A trigger that names no state at all takes everything that is new about
/// the entity, an attribute as well (the same page describes it).
#[tokio::test]
async fn a_state_trigger_without_from_and_to_takes_a_change_of_attributes() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("light.workbench", "on")?;
    let any = Trigger::State {
        entity_id: "light.workbench".into(),
        from: None,
        to: None,
    };
    home.add(rule("any", vec![any], vec![], vec![call("notify", "me")]))?;
    home.set_with("light.workbench", "on", &[("brightness", json!(150))])?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// Somebody who hears of a change before the rule does takes the rule away.
/// The bus tells the rule all the same, because it has made its list before,
/// and the rule does nothing any more.
#[tokio::test]
async fn a_rule_that_is_taken_away_in_the_middle_of_an_event_does_nothing() -> TestResult {
    let mut home = Home::with(&["light.toggle"])?;
    let handle = Arc::new(Mutex::new(None));
    let its_handle = handle.clone();
    let _first = home.listen("state_changed", move |_| {
        let taken = its_handle.lock().ok().and_then(|mut handle| handle.take());
        drop::<Option<AutomationHandle>>(taken);
    });
    let cellar = rule(
        "cellar",
        vec![becomes_on("binary_sensor.cellar_door")],
        vec![],
        vec![call("light", "toggle")],
    );
    let its_rule = home.engine.register(cellar)?;
    if let Ok(mut handle) = handle.lock() {
        *handle = Some(its_rule);
    }
    home.set("binary_sensor.cellar_door", "on")?;
    assert_eq!(home.called().await, NOTHING);
    let is_gone = handle.lock().is_ok_and(|handle| handle.is_none());
    assert!(is_gone, "somebody has heard of it");
    Ok(())
}

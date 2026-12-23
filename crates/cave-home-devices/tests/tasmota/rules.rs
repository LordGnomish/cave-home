// SPDX-License-Identifier: Apache-2.0
//! Milestone M1 (ROADMAP.md): "an automation can toggle it from a state-change
//! event".

use crate::device::{lamp, light, wall_switch};
use crate::support::{Changes, Hub, Scratch, TestResult, has_run};
use cave_home_hub::AutomationConfig;
use serde_json::json;

/// Whenever the switch for the table changes, the reading lamp does.
fn rule() -> Result<AutomationConfig, serde_json::Error> {
    serde_json::from_value(json!({
        "id": "table",
        "triggers": [
            { "platform": "state", "entity_id": "switch.table", "from": "off", "to": "on" },
            { "platform": "state", "entity_id": "switch.table", "from": "on", "to": "off" },
        ],
        "actions": [{
            "action": "service", "domain": "light", "service": "toggle",
            "data": { "entity_id": "light.reading_lamp" },
        }],
    }))
}

#[tokio::test]
async fn a_switch_at_the_wall_toggles_a_lamp_in_another_room() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    hub.home.automations().add(rule()?)?;
    let switch = wall_switch().plug_in(&hub).await?;
    let mut lamp = light(&json!({ "Dimmer": 40 })).plug_in(&hub).await?;
    hub.until_it_is("switch.table", "off").await?;
    hub.until_it_is("light.reading_lamp", "off").await?;
    let mut changes = Changes::of(&hub.home);
    let on_and_off = [("on", "1"), ("off", "0")];
    for (times, (state, payload)) in (1..=10).zip(on_and_off.into_iter().cycle()) {
        switch.press(0)?;
        let command = lamp.command().await?;
        assert_eq!(
            (&*command.topic, &*command.payload),
            ("cmnd/lamp/POWER1", payload)
        );
        hub.until_it_is("light.reading_lamp", state).await?;
        has_run(&hub.home, "table", times).await?;
    }
    // The other half of the switch is none of its business.
    switch.press(1)?;
    hub.until_it_is("switch.sofa", "off").await?;
    assert_eq!(
        changes.so_far("light.reading_lamp"),
        ["on", "off"].repeat(5)
    );
    assert_eq!(lamp.commands_so_far(), []);
    hub.stop().await
}

/// The switch had no power for a while. Nobody has pressed it.
#[tokio::test]
async fn a_switch_that_comes_back_toggles_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    hub.home.automations().add(rule()?)?;
    let switch = wall_switch().plug_in(&hub).await?;
    let mut lamp = light(&json!({ "Dimmer": 40 })).plug_in(&hub).await?;
    hub.until_it_is("light.reading_lamp", "off").await?;
    hub.until_it_is("switch.table", "off").await?;
    let switch = switch.unplug().await?;
    hub.until_it_is("switch.table", "unavailable").await?;
    let switch = switch.plug_in(&hub).await?;
    hub.until_it_is("switch.table", "off").await?;
    switch.press(0)?;
    lamp.command().await?;
    hub.until_it_is("light.reading_lamp", "on").await?;
    has_run(&hub.home, "table", 1).await?;
    assert_eq!(lamp.commands_so_far(), []);
    hub.stop().await
}

/// A rule can wait for a lamp that comes later.
#[tokio::test]
async fn a_rule_that_was_there_first_knows_a_new_lamp() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let data = json!({ "entity_id": "switch.sofa" });
    hub.home.automations().add(serde_json::from_value(json!({
        "id": "welcome",
        "triggers": [{ "platform": "state", "entity_id": "switch.reading_lamp", "to": "on" }],
        "actions": [{ "action": "service", "domain": "switch", "service": "turn_off", "data": data }],
    }))?)?;
    let mut switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.sofa", "on").await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    lamp.press(0)?;
    assert_eq!(switch.command().await?.topic, "cmnd/wall/POWER2");
    hub.until_it_is("switch.sofa", "off").await?;
    hub.stop().await
}

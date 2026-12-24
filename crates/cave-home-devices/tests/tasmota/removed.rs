// SPDX-License-Identifier: Apache-2.0
//! A lamp that says for one connection that it has no light. The documentation
//! has a small firmware that a device starts while its own is renewed
//! (Safeboot), and does not say what that reports; a wrong module, set for a
//! minute, does the same.

use crate::device::{Device, light, wall_switch};
use crate::log::Log;
use crate::support::{Hub, Scratch, TestResult};
use cave_home_hub::AutomationConfig;
use serde_json::{Map, json};

const LAMP: &str = "light.reading_lamp";

/// Whenever the switch for the table goes on, so does the reading lamp.
fn rule() -> Result<AutomationConfig, serde_json::Error> {
    serde_json::from_value(json!({
        "id": "table",
        "triggers": [{
            "platform": "state", "entity_id": "switch.table", "from": "off", "to": "on",
        }],
        "actions": [{
            "action": "service", "domain": "light", "service": "turn_on",
            "data": { "entity_id": LAMP },
        }],
    }))
}

#[tokio::test]
async fn a_lamp_that_was_without_its_light_is_found_by_its_rules_again() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    hub.home.automations().add(rule()?)?;
    let switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.table", "off").await?;
    let lamp = light(&json!({ "Dimmer": 40 })).plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let kitchen = hub.home.areas().create("Kitchen")?;
    hub.home.entities().set_area(LAMP, Some(&kitchen.id))?;
    // The household calls it something else by now. Its id is as it was.
    let lamp = Device {
        name: "Bedside lamp".to_owned(),
        ..lamp.unplug().await?
    };

    let without = Device {
        outputs: Vec::new(),
        light: Map::new(),
        ..lamp.clone()
    };
    let without = without.plug_in(&hub).await?;
    assert_eq!(
        log.line(1).await?,
        "the device with the topic `lamp` has no `light.reading_lamp` any more, so your home has \
         taken it out; if the device has it again, your home knows it again, with its name, its \
         room and your rules"
    );
    assert_eq!(hub.ids(), ["switch.sofa", "switch.table"]);
    without.unplug().await?;

    let mut lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let state = hub.home.states().get(LAMP).ok_or("no state")?;
    assert_eq!(state.name(), "Bedside lamp");
    assert_eq!(hub.home.entities().area_of(LAMP), Some(kitchen));
    switch.press(0)?;
    assert_eq!(lamp.command().await?.topic, "cmnd/lamp/POWER1");
    hub.until_it_is(LAMP, "on").await?;
    log.line(1).await?;
    hub.stop().await
}

/// A person sets up a device with two outputs as one light. That is one line
/// for both, and none for what has never been there.
#[tokio::test]
async fn what_a_device_does_not_have_any_more_is_one_line_in_the_log() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.sofa", "on").await?;
    hub.until_it_is("switch.table", "off").await?;
    assert_eq!(log.lines(), [""; 0]);
    let switch = switch.unplug().await?;
    let one = Device {
        output_names: vec!["Tasmota".to_owned()],
        outputs: vec![true],
        light: light(&json!({ "Dimmer": 40 })).light,
        ..switch
    };
    let _one = one.plug_in(&hub).await?;
    let line = log.line(1).await?;
    let both = "the device with the topic `wall` has no `switch.sofa`, `switch.table` any more";
    assert!(line.starts_with(both), "{line}");
    hub.until_it_is("light.living_room", "on").await?;
    assert_eq!(hub.ids(), ["light.living_room"]);
    log.line(1).await?;
    hub.stop().await
}

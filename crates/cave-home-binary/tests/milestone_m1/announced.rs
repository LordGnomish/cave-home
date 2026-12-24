// SPDX-License-Identifier: Apache-2.0
//! A bridge that speaks for a lamp and a thermometer, and says what they are: in
//! the home without a word in any file. Every name and value is of a home of
//! ours, and no program was looked at.

use crate::browser::{Phone, tiles};
use crate::program::{Access, Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use crate::wire::{Heard, Wire};
use serde_json::{Value, json};
use std::fs;

const LAMP: &str = "light.porch_lamp";
const WARMTH: &str = "sensor.garden_temperature";

/// When it is warm in the garden the lamp goes on.
const RULE: &str = "
- alias: A warm evening
  triggers:
    - trigger: numeric_state
      entity_id: sensor.garden_temperature
      above: 20
  actions:
    - action: light.turn_on
      target:
        entity_id: light.porch_lamp
      data:
        brightness: 100
";

/// A bridge that is connected to the home.
struct Bridge(Wire);

impl Bridge {
    /// It signs in, says what it speaks for, and how that is. The home keeps all
    /// of it.
    async fn plug_in(access: &Access, prefix: &str) -> Result<Self, TestError> {
        let wire = Wire::connect(access, "bridge", "bridge/there");
        let mut bridge = Self(within("a connection", wire).await??);
        bridge.0.subscribe("bridge/lamp/set").await?;
        for (kind, name, says) in [("light", "lamp", lamp()), ("sensor", "garden", garden())] {
            let topic = format!("{prefix}/{kind}/bridge/{name}/config");
            bridge.0.publish(&topic, &says.to_string(), true).await?;
        }
        bridge.0.publish("bridge/there", "Online", true).await?;
        bridge.says("lamp", &json!({ "state": "OFF" })).await?;
        bridge.says("garden", &json!({ "t": 12.5 })).await?;
        Ok(bridge)
    }

    async fn says(&mut self, name: &str, what: &Value) -> TestResult {
        let topic = format!("bridge/{name}");
        self.0.publish(&topic, &what.to_string(), true).await
    }

    /// The next thing it is told.
    async fn hears(&mut self) -> Result<Heard, TestError> {
        let packet = within("a command", self.0.packet()).await??;
        self.0.take_in(packet.ok_or("the home has gone")?).await
    }
}

fn about(name: &str, more: &Value) -> Value {
    let mut says = json!({
        "availability_topic": "bridge/there",
        "payload_available": "Online",
        "payload_not_available": "Offline",
        "state_topic": format!("bridge/{name}"),
        "unique_id": format!("bridge-{name}"),
    });
    if let (Some(says), Some(more)) = (says.as_object_mut(), more.as_object()) {
        says.extend(more.clone());
    }
    says
}

fn lamp() -> Value {
    about(
        "lamp",
        &json!({
            "schema": "json", "brightness": true, "name": null,
            "command_topic": "bridge/lamp/set",
            "device": { "identifiers": ["lamp"], "name": "Porch lamp" },
        }),
    )
}

fn garden() -> Value {
    about(
        "garden",
        &json!({
            "device_class": "temperature", "unit_of_measurement": "°C",
            "value_template": "{{ value_json.t }}",
            "device": { "identifiers": ["garden"], "name": "Garden" },
        }),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_bridge_announces_is_in_the_home_and_after_a_restart() -> TestResult {
    let folder = Scratch::new()?;
    let data_dir = folder.path().to_string_lossy();
    fs::write(folder.path().join("automations.yaml"), RULE)?;
    let home = Program::run(folder.path(), &[]).await?;
    let access = home.for_devices()?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    let mut bridge = Bridge::plug_in(&access, "homeassistant").await?;
    phone.sees(&mut page, "Porch lamp", "Off").await?;
    phone
        .sees(&mut page, "Garden Temperature", "12.5 °C")
        .await?;

    // Somebody presses its button.
    phone.press("Porch lamp").await?;
    let told = Heard {
        topic: "bridge/lamp/set".to_owned(),
        payload: r#"{"state":"ON"}"#.to_owned(),
    };
    assert_eq!(bridge.hears().await?, told);
    // The rule switches it as well.
    bridge.says("garden", &json!({ "t": 21 })).await?;
    let told = r#"{"state":"ON","brightness":100}"#;
    assert_eq!(bridge.hears().await?.payload, told);
    bridge
        .says("lamp", &json!({ "state": "ON", "brightness": 100 }))
        .await?;
    page.hears_that_it_is(LAMP, "On").await?;

    let said = home.stop().await?;
    page.wait_for_the_end().await?;
    assert!(
        !said.iter().any(|line| line.contains("introduce")),
        "{said:#?}"
    );
    let names = says(&["devices", "--data-dir", &data_dir])?;
    for id in [LAMP, WARMTH] {
        assert!(names.contains(id), "{id}: {names}");
    }

    // They are there before the bridge is back, and then as they are now.
    let home = Program::run(folder.path(), &[]).await?;
    phone.address = home.page()?;
    let known = tiles(&phone.home().await?);
    let known: Vec<&str> = known.iter().map(|tile| &*tile.name).collect();
    assert_eq!(known, ["Porch lamp", "Garden Temperature"]);
    let mut page = phone.leave_open().await?;
    let mut bridge = Bridge::plug_in(&home.for_devices()?, "homeassistant").await?;
    phone.sees(&mut page, "Porch lamp", "Off").await?;
    phone.press("Porch lamp").await?;
    assert_eq!(bridge.hears().await?.payload, r#"{"state":"ON"}"#);
    home.stop().await?;
    page.wait_for_the_end().await?;
    assert_eq!(says(&["devices", "--data-dir", &data_dir])?, names);
    Ok(())
}

/// A press on the remote control sets the fan going.
const PRESSED: &str = "
- alias: Fresh air
  triggers:
    - trigger: state
      entity_id: event.remote_control_button_1_short_press
  actions:
    - action: fan.turn_on
      target:
        entity_id: fan.window
      data:
        percentage: 40
";

/// A button that is there for rules alone, and a fan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_button_of_a_remote_control_begins_a_rule() -> TestResult {
    let folder = Scratch::new()?;
    fs::write(folder.path().join("automations.yaml"), PRESSED)?;
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    let mut bridge = Bridge::plug_in(&home.for_devices()?, "homeassistant").await?;
    bridge.0.subscribe("bridge/fan/+").await?;
    let button = json!({
        "automation_type": "trigger", "type": "short_press", "subtype": "button_1",
        "topic": "bridge/remote", "payload": "one",
        "device": { "identifiers": ["remote"], "name": "Remote control" },
    });
    let fan = json!({
        "name": "Window", "command_topic": "bridge/fan/on", "state_topic": "bridge/fan",
        "percentage_command_topic": "bridge/fan/speed",
    });
    for (kind, says) in [("device_automation", button), ("fan", fan)] {
        let topic = format!("homeassistant/{kind}/bridge/other/config");
        bridge.0.publish(&topic, &says.to_string(), true).await?;
    }
    for (state, shown) in [("ON", "On"), ("OFF", "Off")] {
        // The home hears this after all that was said before, and has done by
        // then what the last press began.
        bridge.says("lamp", &json!({ "state": state })).await?;
        phone.sees(&mut page, "Porch lamp", shown).await?;
        bridge.0.publish("bridge/remote", "two", false).await?;
        bridge.0.publish("bridge/remote", "one", false).await?;
        for (topic, payload) in [("bridge/fan/on", "ON"), ("bridge/fan/speed", "40")] {
            let told = bridge.hears().await?;
            assert_eq!((&*told.topic, &*told.payload), (topic, payload));
        }
    }
    home.stop().await?;
    page.wait_for_the_end().await
}

/// Somebody wants another word in front, and later none of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_household_says_whether_and_where() -> TestResult {
    let folder = Scratch::new()?;
    let file = folder.path().join("configuration.yaml");
    fs::write(&file, "mqtt:\n  discovery_prefix: house\n")?;
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    let bridge = Bridge::plug_in(&home.for_devices()?, "house").await?;
    phone.sees(&mut page, "Porch lamp", "Off").await?;
    home.stop().await?;
    drop(bridge);

    let folder = Scratch::new()?;
    fs::write(
        folder.path().join("configuration.yaml"),
        "mqtt:\n  discovery: false\n",
    )?;
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    let access = home.for_devices()?;
    let bridge = Bridge::plug_in(&access, "homeassistant").await?;
    let wall = crate::tasmota::wall_switch().plug_in(&access).await?;
    phone.sees(&mut page, "Wall switch", "Off").await?;
    assert_eq!(tiles(&phone.home().await?).len(), 1);
    home.stop().await?;
    drop((bridge, wall));
    Ok(())
}

// SPDX-License-Identifier: Apache-2.0
//! A device that the hub speaks to itself, and that introduces itself here as
//! well, is in the home once.

use crate::support::{Hub, Scratch, TestResult, lamp, place, plug_in};
use cave_home_hub::{DeviceInfo, NewEntity};
use serde_json::{Value, json};

const ADDRESS: &str = "00:00:5e:00:53:01";

/// What the adapter for Tasmota devices adds for a plug.
fn plug() -> NewEntity {
    NewEntity {
        platform: "tasmota".to_owned(),
        unique_id: "00005E005301-1".to_owned(),
        domain: "switch".to_owned(),
        name: "Plug".to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![("tasmota".to_owned(), "00005E005301".to_owned())],
            connections: vec![("mac".to_owned(), ADDRESS.to_owned())],
            ..DeviceInfo::default()
        }),
    }
}

/// The same plug as it introduces itself, known by `device`.
fn announced(device: &Value) -> Value {
    json!({
        "command_topic": "cmnd/plug/POWER", "state_topic": "stat/plug/POWER",
        "name": null, "unique_id": "plug", "device": device,
    })
}

#[tokio::test]
async fn a_device_the_hub_speaks_to_itself_is_not_added_again() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    hub.home.add_entity(plug(), None)?;
    hub.listen().await?;
    let device = hub.device("plug").await?;
    // By its address, by its address as a name, and by the second half of it.
    let known = [
        json!({ "name": "A", "connections": [["mac", "00-00-5E-00-53-01"]] }),
        json!({ "name": "B", "identifiers": "00005E005301" }),
        json!({ "name": "C", "identifiers": ["005301"] }),
    ];
    for (number, device_info) in known.iter().enumerate() {
        let topic = format!("homeassistant/switch/{number}/config");
        device.say(&topic, announced(device_info)).await?;
    }
    let lamp = plug_in(&hub, "reading").await?;
    assert_eq!(hub.ids(), ["light.reading", "switch.plug"]);
    lamp.say(&place("reading"), "").await?;
    hub.until_it_is_gone("light.reading").await?;
    hub.stop().await
}

/// Which of the two is first is a matter of moments.
#[tokio::test]
async fn it_goes_when_the_hub_begins_to_speak_to_it_and_comes_back_when_it_ends() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("plug").await?;
    let info = json!({ "name": "Announced", "connections": [["mac", ADDRESS]] });
    device
        .say_for_later("homeassistant/switch/plug/config", announced(&info))
        .await?;
    device.say_for_later("stat/plug/POWER", "ON").await?;
    hub.until_it_is("switch.announced", "on").await?;
    let native = hub.home.add_entity(plug(), None)?;
    hub.until_it_is_gone("switch.announced").await?;
    assert_eq!(hub.ids(), [&*native]);
    // The entity of the hub is still of the same device.
    assert_eq!(hub.home.devices().list().len(), 1);
    hub.home.remove_entity(&native)?;
    hub.until_it_is("switch.announced", "on").await?;
    assert_eq!(hub.ids(), ["switch.announced"]);
    hub.stop().await
}

#[tokio::test]
async fn others_with_a_similar_address_are_shown() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    hub.home.add_entity(plug(), None)?;
    hub.listen().await?;
    let device = hub.device("others").await?;
    let others = ["5301", "00005E005302", "5E0053"];
    for (number, id) in others.iter().enumerate() {
        let mut says = lamp(&format!("lamp{number}"));
        says["device"]["identifiers"] = json!(id);
        device.say(&place(&format!("lamp{number}")), says).await?;
    }
    hub.until("all are there", |hub| hub.ids().len() == 4)
        .await?;
    hub.stop().await
}

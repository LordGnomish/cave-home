// SPDX-License-Identifier: Apache-2.0
//! A device that the hub speaks to itself, and that introduces itself here as
//! well, is in the home once.

use crate::support::{Hub, Scratch, TestResult, lamp, place, plug_in};
use cave_home_devices::tasmota::Tasmota;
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
        // A part of it that is a device, too.
        json!({
            "name": "D", "identifiers": "00005E005301",
            "child_device": { "name": "Socket", "identifiers": "socket" },
        }),
    ];
    for (number, device_info) in known.iter().enumerate() {
        let topic = format!("homeassistant/switch/{number}/config");
        device.say(&topic, announced(device_info)).await?;
    }
    let lamp = plug_in(&hub, "reading").await?;
    assert_eq!(hub.ids(), ["light.hall_reading", "switch.plug"]);
    lamp.say(&place("reading"), "").await?;
    hub.until_it_is_gone("light.hall_reading").await?;
    hub.stop().await
}

/// A robot vacuum has no hardware address here. It is known by its own id and by
/// its name on the broker, and it introduces itself with that name.
#[tokio::test]
async fn a_robot_the_hub_speaks_to_itself_is_not_added_again() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("robot").await?;
    let says = |name: &str| {
        json!({
            "name": name, "command_topic": "c", "state_topic": "s", "unique_id": name,
            "device": { "name": "Robot", "identifiers": [name] },
        })
    };
    for name in ["Robbie", "PlainBlueFox", "Rob"] {
        let topic = format!("homeassistant/vacuum/{name}/config");
        device.say(&topic, says(name)).await?;
    }
    let (robbie, fox) = ("vacuum.robot_robbie", "vacuum.robot_plainbluefox");
    hub.until("all three are there", |hub| hub.ids().len() == 3)
        .await?;
    let own = NewEntity {
        platform: "valetudo".to_owned(),
        unique_id: "PlainBlueFox/vacuum".to_owned(),
        domain: "vacuum".to_owned(),
        name: "Upstairs".to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![
                ("valetudo".to_owned(), "PlainBlueFox".to_owned()),
                ("mqtt".to_owned(), "Robbie".to_owned()),
            ],
            ..DeviceInfo::default()
        }),
    };
    hub.home.add_entity(own, None)?;
    hub.until_it_is_gone(robbie).await?;
    hub.until_it_is_gone(fox).await?;
    assert_eq!(hub.ids(), ["vacuum.robot_rob", "vacuum.upstairs"]);
    hub.stop().await
}

/// The adapters for `ESPHome` and for `OpenDTU` start with the home, too.
#[tokio::test]
async fn a_device_with_esphome_and_an_inverter_are_there_once() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let own = |platform: &str, id: &str, connections| NewEntity {
        platform: platform.to_owned(),
        unique_id: format!("{id}-1"),
        domain: "sensor".to_owned(),
        name: platform.to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![(platform.to_owned(), id.to_owned())],
            connections,
            ..DeviceInfo::default()
        }),
    };
    let mac = vec![("mac".to_owned(), ADDRESS.to_owned())];
    hub.home
        .add_entity(own("esphome", "00:00:5E:00:53:01", mac), None)?;
    hub.home
        .add_entity(own("opendtu", "114100000001", Vec::new()), None)?;
    hub.listen().await?;
    let device = hub.device("both").await?;
    for id in ["00005e005301", "114100000001"] {
        let topic = format!("homeassistant/switch/{id}/config");
        let about = json!({ "name": id, "identifiers": id });
        let mut says = announced(&about);
        says["unique_id"] = json!(id);
        device.say(&topic, says).await?;
    }
    plug_in(&hub, "reading").await?;
    let once = ["light.hall_reading", "sensor.esphome", "sensor.opendtu"];
    assert_eq!(hub.ids(), once);
    hub.stop().await
}

/// Whichever adapter brings it in: nobody has to be told of a new one. That
/// somebody sees a device in the network does not bring it into the home.
#[tokio::test]
async fn any_adapter_with_the_same_address_counts() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("plug").await?;
    let about = json!({ "name": "Announced", "connections": [["mac", ADDRESS]] });
    device
        .say("homeassistant/switch/plug/config", announced(&about))
        .await?;
    hub.until("it is there", |hub| hub.ids().len() == 1).await?;
    let mut seen = plug();
    seen.platform = "network".to_owned();
    seen.domain = "device_tracker".to_owned();
    seen.unique_id = "seen".to_owned();
    hub.home.add_entity(seen, None)?;
    plug_in(&hub, "reading").await?;
    let both = [
        "device_tracker.plug",
        "light.hall_reading",
        "switch.announced",
    ];
    hub.until("all of them are there", |hub| hub.ids() == both)
        .await?;
    let mut own = plug();
    own.platform = "something_new".to_owned();
    hub.home.add_entity(own, None)?;
    hub.until_it_is_gone("switch.announced").await?;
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

/// The network of the house has a switch that keeps the device out, and knows
/// nothing else of it.
#[tokio::test]
async fn one_that_only_the_network_knows_is_added() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let pause = NewEntity {
        platform: "unifi".to_owned(),
        unique_id: format!("block-{ADDRESS}"),
        ..plug()
    };
    let pause = hub.home.add_entity(pause, None)?;
    hub.listen().await?;
    let device = hub.device("plug").await?;
    let info = json!({ "name": "Announced", "connections": [["mac", ADDRESS]] });
    device
        .say_for_later("homeassistant/switch/plug/config", announced(&info))
        .await?;
    device.say_for_later("stat/plug/POWER", "ON").await?;
    hub.until_it_is("switch.announced", "on").await?;
    assert_eq!(hub.ids(), ["switch.announced".to_owned(), pause]);
    hub.stop().await
}

/// It was announced before the restart, and since then the hub speaks to it.
#[tokio::test]
async fn one_from_before_the_restart_goes_as_well() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let info = json!({ "name": "Announced", "connections": [["mac", ADDRESS]] });
    let topic = "homeassistant/switch/plug/config";
    let device = hub.device("plug").await?;
    device.say(topic, announced(&info)).await?;
    let lamp = plug_in(&hub, "reading").await?;
    drop((device, lamp));
    hub.stop().await?;

    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let native = hub.home.add_entity(plug(), None)?;
    hub.listen().await?;
    let device = hub.device("plug").await?;
    device.say(topic, announced(&info)).await?;
    hub.until_it_is_gone("switch.announced").await?;
    // The lamp has not said anything yet, and is no matter of this.
    assert_eq!(hub.ids(), ["light.hall_reading".to_owned(), native]);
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

/// What a Tasmota device answers to a question of the hub.
fn answer(topic: &str, payload: &str) -> (&'static str, Value) {
    match (topic, payload) {
        ("cmnd/plug/Status", "5") => (
            "stat/plug/STATUS5",
            json!({ "StatusNET": { "Hostname": "plug", "Mac": ADDRESS } }),
        ),
        ("cmnd/plug/Status", "11") => (
            "stat/plug/STATUS11",
            json!({ "StatusSTS": { "POWER": "ON" } }),
        ),
        ("cmnd/plug/Status", "2") => (
            "stat/plug/STATUS2",
            json!({ "StatusFWR": { "Version": "1.0.0" } }),
        ),
        ("cmnd/plug/Status", _) => (
            "stat/plug/STATUS",
            json!({ "Status": { "Module": 1, "FriendlyName": ["Plug"] } }),
        ),
        ("cmnd/plug/DeviceName", _) => ("stat/plug/RESULT", json!({ "DeviceName": "Plug" })),
        _ => ("stat/plug/RESULT", json!({ "Command": "Unknown" })),
    }
}

/// Both adapters at one broker, and a plug that speaks to both.
#[tokio::test]
async fn a_plug_both_adapters_know_is_there_once() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let client = hub.server.local_client("tasmota").await?;
    let native = Tasmota::start(client, hub.home.clone()).await?;
    let mut plug = hub.device("plug").await?;
    plug.listen("cmnd/plug/#").await?;
    let info = json!({ "name": "Announced", "identifiers": ["005301"] });
    plug.say_for_later("homeassistant/switch/plug/config", announced(&info))
        .await?;
    hub.until("it has introduced itself", |hub| {
        hub.state("switch.announced").is_some()
    })
    .await?;
    plug.say_for_later("tele/plug/LWT", "Online").await?;
    plug.say("stat/plug/RESULT", json!({ "POWER": "ON" }))
        .await?;
    let answering = tokio::spawn(async move {
        // Until the broker has ended.
        while let Ok((topic, payload)) = plug.hear().await {
            let (topic, answer) = answer(&topic, &payload);
            if plug.say(topic, answer).await.is_err() {
                break;
            }
        }
    });
    hub.until("it is there once, and the hub speaks to it", |hub| {
        let entities = hub.home.entities().list();
        entities.len() == 1 && entities[0].platform == "tasmota"
    })
    .await?;
    answering.abort();
    native.stop().await;
    hub.stop().await
}

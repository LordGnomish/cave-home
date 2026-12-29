// SPDX-License-Identifier: Apache-2.0
//! Topics are where devices are reached, not who they are: a device that gets
//! another one stays the same, and another device can take its place.

use crate::device::{Device, lamp, light, wall_switch};
use crate::log::Log;
use crate::support::{Changes, Hub, Scratch, TestResult, broker};
use cave_home_devices::tasmota::Tasmota;
use cave_home_hub::NewEntity;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

const LAMP: &str = "switch.reading_lamp";

/// `SetOption10` says what a device leaves behind at its old topic: nothing
/// (it takes `Online` away), or `Offline`.
#[tokio::test]
async fn a_device_that_gets_another_topic_is_the_same_device() -> TestResult {
    for left_behind in ["", "Offline"] {
        let scratch = Scratch::new()?;
        let hub = Hub::start(&scratch).await?;
        let lamp = lamp().plug_in(&hub).await?;
        hub.until_it_is(LAMP, "off").await?;
        let before = hub.home.entities().list();

        let mut lamp = lamp.leaves().await?;
        hub.says_for_later("tele/lamp/LWT", left_behind).await?;
        hub.until_it_is(LAMP, "unavailable").await?;
        lamp.topic = "window_lamp".to_owned();
        lamp.outputs = vec![true];
        let mut lamp = lamp.plug_in(&hub).await?;
        hub.until_it_is(LAMP, "on").await?;
        assert_eq!(hub.home.entities().list(), before);

        // It hears commands at its new topic, and is seen there.
        hub.call("switch.turn_off", LAMP, json!({})).await?;
        assert_eq!(lamp.command().await?.topic, "cmnd/window_lamp/POWER1");
        hub.until_it_is(LAMP, "off").await?;
        lamp.press(0)?;
        hub.until_it_is(LAMP, "on").await?;
        hub.stop().await?;
    }
    Ok(())
}

/// Nothing says that it has left the old topic: it was cut off while the hub
/// heard it, and is back at another one first.
#[tokio::test]
async fn a_device_is_where_it_was_heard_last() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let old = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let mut changes = Changes::of(&hub.home);
    let lamp = Device {
        topic: "window_lamp".to_owned(),
        outputs: vec![true],
        ..lamp()
    };
    // Its client identifier is made of its address, so the broker closes the
    // old connection, and publishes `Offline` for it. That is for the old topic.
    let new = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "on").await?;
    old.unplug().await?;
    assert_eq!(changes.so_far(LAMP), ["unavailable", "unknown", "on"]);

    // What is said at the old topic is not about the lamp any more.
    hub.says("stat/lamp/RESULT", r#"{"POWER":"OFF"}"#).await?;
    new.press(0)?;
    hub.until_it_is(LAMP, "off").await?;
    new.press(0)?;
    hub.until_it_is(LAMP, "on").await?;
    assert_eq!(changes.so_far(LAMP), ["off", "on"]);
    assert_eq!(hub.ids(), [LAMP]);
    hub.stop().await
}

#[tokio::test]
async fn another_device_at_the_same_topic_is_another_device() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let first = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let first = first.unplug().await?;
    hub.until_it_is(LAMP, "unavailable").await?;

    // The household has put another lamp in its place. What that one says is
    // never taken for the state of the first one.
    let mut changes = Changes::of(&hub.home);
    let second = Device {
        address: "00:00:5E:00:53:0A".to_owned(),
        name: "New lamp".to_owned(),
        outputs: vec![true],
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is("switch.new_lamp", "on").await?;
    assert_eq!(hub.home.devices().list().len(), 2);
    second.press(0)?;
    hub.until_it_is("switch.new_lamp", "off").await?;
    assert_eq!(hub.state(LAMP).as_deref(), Some("unavailable"));
    assert_eq!(changes.so_far(LAMP), [""; 0]);

    // The first one is back, at a topic of its own.
    let _first = Device {
        topic: "old_lamp".to_owned(),
        ..first
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(hub.state("switch.new_lamp").as_deref(), Some("off"));
    assert_eq!(hub.ids(), ["switch.new_lamp", LAMP]);
    hub.stop().await
}

/// A person connects a device first and says what it is afterwards. It starts
/// again then, and is no longer what it was.
#[tokio::test]
async fn a_device_that_was_set_up_anew_is_what_it_is_now() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let two = Device {
        output_names: vec!["Tasmota".to_owned(); 2],
        outputs: vec![false, false],
        ..lamp()
    };
    let two = two.plug_in(&hub).await?;
    hub.until_it_is("switch.reading_lamp_1", "off").await?;
    hub.until_it_is("switch.reading_lamp_2", "off").await?;

    let two = two.unplug().await?;
    let one = Device {
        output_names: vec!["Tasmota".to_owned()],
        outputs: vec![true],
        light: light(&json!({ "Dimmer": 40 })).light,
        ..two
    };
    let one = one.plug_in(&hub).await?;
    hub.until_it_is("light.reading_lamp", "on").await?;
    hub.until("the end of the others", |hub| {
        hub.ids() == ["light.reading_lamp"]
    })
    .await?;
    assert_eq!(hub.state("switch.reading_lamp_1"), None);
    assert_eq!(hub.home.devices().list().len(), 1);

    // The other way round, and while the hub was off.
    let one = one.unplug().await?;
    hub.stop().await?;
    let hub = Hub::start(&scratch).await?;
    let relay = Device {
        light: lamp().light,
        ..one
    };
    let _relay = relay.plug_in(&hub).await?;
    // This output was a switch before, and is the same one again.
    hub.until_it_is("switch.reading_lamp_1", "on").await?;
    hub.until("the end of the light", |hub| {
        hub.ids() == ["switch.reading_lamp_1"]
    })
    .await?;
    hub.stop().await
}

/// Only its own things go.
#[tokio::test]
async fn what_belongs_to_other_devices_stays() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    // Another family of devices can use the same ids.
    let other = NewEntity {
        platform: "other".to_owned(),
        unique_id: "00005E005301-7".to_owned(),
        domain: "sensor".to_owned(),
        name: "Other".to_owned(),
        device: None,
    };
    hub.home.add_entity(other, None)?;
    let switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.table", "off").await?;
    hub.until_it_is("switch.sofa", "on").await?;
    let _switch = switch.unplug().await?;
    hub.until_it_is("switch.table", "unavailable").await?;

    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let lamp = lamp.unplug().await?;
    let _lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let known = ["sensor.other", LAMP, "switch.sofa", "switch.table"];
    assert_eq!(hub.ids(), known);
    hub.stop().await
}

#[tokio::test]
async fn another_name_is_shown_and_the_id_stays() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    let name = |hub: &Hub| {
        let state = hub.home.states().get(LAMP);
        state.map(|state| state.name())
    };
    // Somebody types `DeviceName Bedside lamp` at the device.
    lamp.says("stat/lamp/RESULT", r#"{"DeviceName":"Bedside lamp"}"#)?;
    hub.until("its name", |hub| {
        name(hub).as_deref() == Some("Bedside lamp")
    })
    .await?;
    // The name of the output comes before that of the device.
    lamp.says("stat/lamp/RESULT", r#"{"FriendlyName1":"Ceiling"}"#)?;
    hub.until("its name", |hub| name(hub).as_deref() == Some("Ceiling"))
        .await?;
    assert_eq!(hub.ids(), [LAMP]);
    assert_eq!(hub.state(LAMP).as_deref(), Some("off"));
    let devices = hub.home.devices().list();
    let names: Vec<_> = devices
        .iter()
        .map(|device| device.name.as_deref())
        .collect();
    assert_eq!(names, [Some("Bedside lamp")]);
    hub.stop().await
}

/// Somebody else says that it is the lamp, and whoever is asked says that it cannot be:
/// here because the lamp is there at its own topic.
#[tokio::test]
async fn a_device_that_cannot_be_another_one_is_left_out() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, broker()).await?;
    let client = hub.server.local_client("tasmota").await?;
    let asked = Arc::new(AtomicU32::new(0));
    let count = asked.clone();
    let can_have = move |topic: &str, address: &str, is_elsewhere: bool| {
        assert_eq!(address, "00:00:5E:00:53:01");
        count.fetch_add(u32::from(topic == "lamp"), Ordering::Relaxed);
        !is_elsewhere
    };
    let adapter = Tasmota::start_with(client, hub.home.clone(), can_have);
    hub.adapter = Some(adapter.await?);
    // It can have got a sign-in of its own while it was away.
    for times in 1..3 {
        let lamp = lamp().plug_in(&hub).await?;
        hub.until_it_is(LAMP, "off").await?;
        assert_eq!(asked.load(Ordering::Relaxed), times);
        lamp.unplug().await?;
        hub.until_it_is(LAMP, "unavailable").await?;
    }
    let mut lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    for _ in 0..3 {
        hub.says("tele/porch/LWT", "Online").await?;
        let address = r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#;
        hub.says("stat/porch/STATUS5", address).await?;
        hub.says("stat/porch/POWER", "ON").await?;
    }
    let line = log.line(1).await?;
    assert!(
        line.contains("the topic `porch` has the MAC address of another one"),
        "{line}"
    );
    hub.call("switch.turn_on", LAMP, json!({})).await?;
    assert_eq!(lamp.command().await?.topic, "cmnd/lamp/POWER1");
    hub.until_it_is(LAMP, "on").await?;
    assert_eq!(hub.ids(), [LAMP]);
    assert_eq!(log.lines().len(), 1, "{:?}", log.lines());
    hub.stop().await
}

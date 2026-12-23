// SPDX-License-Identifier: Apache-2.0
//! How a device gets into the home, and what the home then knows of it.

use crate::device::{Device, lamp, light, wall_switch};
use crate::support::{Changes, Hub, Scratch, TestError, TestResult, broker};
use cave_home_hub::{DeviceEntry, State};
use serde_json::json;
use std::collections::BTreeSet;

const LAMP: &str = "switch.reading_lamp";

/// What the home knows of the only device there is.
fn only_device(hub: &Hub) -> Result<DeviceEntry, TestError> {
    let mut devices = hub.home.devices().list();
    assert_eq!(devices.len(), 1, "{devices:?}");
    devices.pop().ok_or_else(|| "no device".into())
}

fn one(kind: &str, value: &str) -> BTreeSet<(String, String)> {
    BTreeSet::from([(kind.to_owned(), value.to_owned())])
}

#[tokio::test]
async fn a_lamp_that_is_plugged_in_for_the_first_time_is_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut changes = Changes::of(&hub.home);
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(changes.so_far(LAMP), ["unknown", "off"]);
    assert_eq!(hub.ids(), [LAMP]);

    let state = hub.home.states().get(LAMP).ok_or("no state")?;
    assert_eq!(state.name(), "Reading lamp");
    let entity = hub.home.entities().get(LAMP).ok_or("no entity")?;
    assert_eq!(entity.platform, "tasmota");
    // For ever: the address, and the number of the output.
    assert_eq!(entity.unique_id, "00005E005301-1");
    let device = only_device(&hub)?;
    assert_eq!(entity.device_id.as_ref(), Some(&device.id));
    assert_eq!(device.identifiers, one("tasmota", "00005E005301"));
    assert_eq!(device.connections, one("mac", "00:00:5e:00:53:01"));
    assert_eq!(device.name.as_deref(), Some("Reading lamp"));
    assert_eq!(device.manufacturer.as_deref(), Some("Tasmota"));
    assert_eq!(device.model.as_deref(), Some("Relay board"));
    assert_eq!(device.sw_version.as_deref(), Some("12.4.0(plugs)"));
    hub.stop().await
}

#[tokio::test]
async fn a_lamp_that_was_there_before_the_hub_listened_is_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, broker()).await?;
    let mut ear = hub.listener("stat/lamp/POWER").await?;
    let mut lamp = Device {
        outputs: vec![true],
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    // That is the last thing it says by itself.
    ear.next().await?;
    hub.listen().await?;
    hub.until_it_is(LAMP, "on").await?;

    // It said its version when nobody listened. It is asked for it when it is
    // in the home already.
    lamp.is_asked("Status", "2").await?;
    lamp.press(0)?;
    hub.until_it_is(LAMP, "off").await?;
    let device = only_device(&hub)?;
    assert_eq!(device.sw_version.as_deref(), Some("12.4.0(plugs)"));
    assert_eq!(device.model, None, "it is known after the next start");
    hub.stop().await
}

#[tokio::test]
async fn a_device_with_two_outputs_is_two_things_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.sofa", "on").await?;
    hub.until_it_is("switch.table", "off").await?;
    let unique_ids: Vec<String> = hub
        .home
        .entities()
        .list()
        .into_iter()
        .map(|entity| entity.unique_id)
        .collect();
    assert_eq!(unique_ids, ["00005E005302-2", "00005E005302-1"]);
    let device = only_device(&hub)?;
    assert_eq!(device.name.as_deref(), Some("Living room"));

    // One does not move the other, and nothing is said about the other.
    let mut changes = Changes::of(&hub.home);
    let mut repeated = Changes::repeated(&hub.home);
    switch.press(0)?;
    hub.until_it_is("switch.table", "on").await?;
    switch.press(1)?;
    hub.until_it_is("switch.sofa", "off").await?;
    assert_eq!(hub.state("switch.table").as_deref(), Some("on"));
    assert_eq!(changes.so_far("switch.table"), ["on"]);
    for id in ["switch.table", "switch.sofa"] {
        assert_eq!(repeated.so_far(id), [""; 0], "{id}");
    }
    hub.stop().await
}

#[tokio::test]
async fn the_light_of_a_device_with_a_relay_is_a_light_and_the_relay_a_switch() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let fan = Device {
        light: light(&json!({ "Dimmer": 40 })).light,
        output_names: vec!["Fan".to_owned(), "Fan light".to_owned()],
        ..wall_switch()
    };
    let _fan = fan.plug_in(&hub).await?;
    hub.until_it_is("light.fan_light", "on").await?;
    hub.until_it_is("switch.fan", "off").await?;
    assert_eq!(hub.ids(), ["light.fan_light", "switch.fan"]);
    hub.stop().await
}

/// `Tasmota` is what every device is called before somebody gives it a name.
#[tokio::test]
async fn what_has_no_name_is_called_like_its_device_or_its_topic() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let nobody = "Tasmota".to_owned();
    let _switch = Device {
        output_names: vec![nobody.clone(), nobody.clone()],
        ..wall_switch()
    }
    .plug_in(&hub)
    .await?;
    let _lamp = Device {
        topic: "tasmota_005301".to_owned(),
        name: nobody,
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    for (id, name) in [
        ("switch.living_room_1", "Living room 1"),
        ("switch.living_room_2", "Living room 2"),
        ("switch.tasmota_005301", "tasmota_005301"),
    ] {
        hub.until(id, |hub| hub.state(id).is_some()).await?;
        let state = hub.home.states().get(id).ok_or("no state")?;
        assert_eq!(state.name(), name);
    }
    hub.stop().await
}

/// `SetOption104`: a device can be set to have nothing kept by the broker. The
/// hub learns of it with its next report, every five minutes.
#[tokio::test]
async fn a_device_that_has_nothing_kept_is_noticed_with_its_report() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, broker()).await?;
    let mut lamp = Device {
        is_kept: false,
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    // It has said everything it says after a start, and is on.
    hub.says("cmnd/lamp/POWER1", "1").await?;
    lamp.command().await?;

    hub.listen().await?;
    lamp.reports()?;
    hub.until_it_is(LAMP, "on").await?;
    hub.stop().await
}

/// MQTT delivers nothing to a device that has not subscribed yet, and a device
/// says that it is there before it does.
#[tokio::test]
async fn a_device_that_does_not_listen_yet_is_asked_again() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut ear = hub.listener("cmnd/#").await?;
    let lamp = lamp().plug_in_deaf(&hub).await?;
    let first = ("cmnd/lamp/Status".to_owned(), "5".to_owned());
    assert_eq!(ear.next().await?, first);
    // That one was lost.
    lamp.listen()?;
    assert_eq!(ear.next().await?, first);
    hub.until_it_is(LAMP, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_only_measures_is_not_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut sensor = Device {
        topic: "cellar".to_owned(),
        address: "00:00:5E:00:53:03".to_owned(),
        outputs: Vec::new(),
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    sensor.is_asked("Status", "11").await?;
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(hub.ids(), [LAMP]);
    only_device(&hub)?;
    hub.stop().await
}

#[tokio::test]
async fn what_a_device_calls_itself_is_one_line_that_a_page_can_show() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let _lamp = Device {
        name: format!("  Lamp\r\nat\tthe\u{7} window {}", "\u{e4}".repeat(300)),
        module: "Modules ".repeat(80),
        version: "1".repeat(500),
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until("a state", |hub| !hub.home.states().all(None).is_empty())
        .await?;
    let device = only_device(&hub)?;
    let expected = format!("Lamp at the window {}", "\u{e4}".repeat(45));
    assert_eq!(expected.chars().count(), 64);
    assert_eq!(device.name.as_ref(), Some(&expected));
    let names: Vec<String> = hub
        .home
        .states()
        .all(None)
        .iter()
        .map(State::name)
        .collect();
    assert_eq!(names, [expected]);
    // Cut between two words, and no space is left at the end.
    assert_eq!(device.model, Some(["Modules"; 8].join(" ")));
    assert_eq!(device.sw_version, Some("1".repeat(64)));
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! Devices that go and come back, and announcements that change.

use crate::support::{Changes, Hub, Scratch, TestResult, lamp, place, plug_in};
use serde_json::json;

#[tokio::test]
async fn a_lamp_goes_when_its_announcement_goes() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let first = plug_in(&hub, "reading").await?;
    let second = plug_in(&hub, "kitchen").await?;
    first.say_for_later(&place("reading"), "").await?;
    hub.until_it_is_gone("light.hall_reading").await?;
    assert_eq!(hub.ids(), ["light.hall_kitchen"]);
    assert_eq!(hub.home.devices().list().len(), 1);
    // What it still says is about nothing.
    first.say("reading/state", json!({ "state": "ON" })).await?;
    second
        .say("kitchen/state", json!({ "state": "ON" }))
        .await?;
    hub.until_it_is("light.hall_kitchen", "on").await?;
    assert_eq!(hub.ids(), ["light.hall_kitchen"]);
    // It can come back. The broker has kept how it is.
    first
        .say_for_later(&place("reading"), lamp("reading"))
        .await?;
    hub.until_it_is("light.hall_reading", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_lamp_without_power_is_not_available_and_comes_back_as_it_says() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = plug_in(&hub, "reading").await?;
    let mut changes = Changes::of(&hub.home, "state_changed");
    lamp.say("reading/there", "offline").await?;
    hub.until_it_is("light.hall_reading", "unavailable").await?;
    lamp.say("reading/there", "online").await?;
    lamp.say("reading/state", json!({ "state": "ON" })).await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    let states = changes.so_far("light.hall_reading");
    assert_eq!(states, ["unavailable", "off", "on"]);
    hub.stop().await
}

/// Another name, another topic, another room: it is still the same lamp for
/// every automation.
#[tokio::test]
async fn an_announcement_that_changes_keeps_the_id() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = plug_in(&hub, "reading").await?;
    let mut other = lamp("reading");
    other["device"]["name"] = json!("Moon");
    other["state_topic"] = json!("moon/state");
    other["icon"] = json!("mdi:moon-full");
    device.say_for_later(&place("reading"), &other).await?;
    hub.until("it has another name", |hub| {
        hub.attribute("light.hall_reading", "friendly_name") == "Moon"
    })
    .await?;
    device
        .say("reading/state", json!({ "state": "ON", "brightness": 1 }))
        .await?;
    device
        .say("moon/state", json!({ "state": "ON", "brightness": 2 }))
        .await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    assert_eq!(hub.attribute("light.hall_reading", "brightness"), 2);
    assert_eq!(hub.attribute("light.hall_reading", "icon"), "mdi:moon-full");
    assert_eq!(hub.ids(), ["light.hall_reading"]);
    let devices = hub.home.devices().list();
    let names: Vec<_> = devices
        .iter()
        .map(|device| device.name.as_deref())
        .collect();
    assert_eq!(names, [Some("Moon")]);
    hub.stop().await
}

/// One that nobody can use changes nothing.
#[tokio::test]
async fn a_change_that_is_wrong_leaves_the_lamp_as_it_was() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = plug_in(&hub, "reading").await?;
    let mut wrong = lamp("reading");
    wrong["device"]["name"] = json!("Moon");
    wrong["command_topic"] = json!("a/+");
    device.say(&place("reading"), &wrong).await?;
    device.say(&place("reading"), "{").await?;
    device
        .say("reading/state", json!({ "state": "ON" }))
        .await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    assert_eq!(
        hub.attribute("light.hall_reading", "friendly_name"),
        "reading"
    );
    hub.stop().await
}

/// A thing the device does not want to be seen at first can be seen later, and
/// the other way round.
#[tokio::test]
async fn what_is_not_wanted_is_not_shown() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = plug_in(&hub, "reading").await?;
    let signal = |is_wanted: bool| {
        json!({
            "state_topic": "signal", "name": "Signal", "unique_id": "s",
            "enabled_by_default": is_wanted,
        })
    };
    let topic = "homeassistant/sensor/signal/config";
    device.say(topic, signal(false)).await?;
    device
        .say("reading/state", json!({ "state": "ON" }))
        .await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    assert_eq!(hub.ids(), ["light.hall_reading"]);
    device.say(topic, signal(true)).await?;
    hub.until_it_is("sensor.signal", "unknown").await?;
    device.say("signal", "-50").await?;
    hub.until_it_is("sensor.signal", "-50").await?;
    // From then on it belongs to the household.
    device.say(topic, signal(false)).await?;
    device.say("signal", "-60").await?;
    hub.until_it_is("sensor.signal", "-60").await?;
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device: which commands it hears, and what whoever
//! wants it is told when it cannot be reached.

use crate::device::{Device, lamp, light, wall_switch};
use crate::newer::Newer;
use crate::support::{Hub, Scratch, TestResult};
use crate::wire::Heard;
use futures::FutureExt;
use serde_json::json;

fn heard(topic: &str, payload: &str) -> Heard {
    Heard {
        topic: topic.to_owned(),
        payload: payload.to_owned(),
        // Now or not at all: whatever hangs at the relay does not move later,
        // when the device is back.
        qos: 0,
        retained: false,
    }
}

#[tokio::test]
async fn a_lamp_is_switched_by_the_services_of_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = lamp().plug_in(&hub).await?;
    let id = "switch.reading_lamp";
    hub.until_it_is(id, "off").await?;
    for (service, payload, state) in [
        ("switch.turn_on", "1", "on"),
        ("switch.toggle", "0", "off"),
        ("homeassistant.toggle", "1", "on"),
        ("switch.turn_off", "0", "off"),
    ] {
        hub.call(service, id, json!({})).await?;
        assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", payload));
        hub.until_it_is(id, state).await?;
    }
    // Nothing of it is kept for a device that connects later, no question
    // either.
    let mut ear = hub.listener("cmnd/#").await?;
    hub.says("cmnd/end", "").await?;
    assert_eq!(ear.next().await?.0, "cmnd/end");
    hub.stop().await
}

/// A relay does not say what it moves, and it can be a gate. What somebody wants
/// of it counts for ten seconds.
#[tokio::test]
async fn a_command_says_how_long_it_counts() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let _lamp = lamp().plug_in(&hub).await?;
    let id = "switch.reading_lamp";
    hub.until_it_is(id, "off").await?;
    let mut newer = Newer::at(hub.address, "cmnd/lamp/POWER1").await?;
    for (service, payload) in [("switch.turn_on", "1"), ("switch.turn_off", "0")] {
        hub.call(service, id, json!({})).await?;
        assert_eq!(newer.hears().await?, (payload.to_owned(), Some(10)));
    }
    hub.stop().await
}

#[tokio::test]
async fn a_light_goes_on_with_the_brightness_somebody_wants() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = light(&json!({ "Dimmer": 20 })).plug_in(&hub).await?;
    let id = "light.reading_lamp";
    hub.until_it_is(id, "off").await?;
    let brightness = |hub: &Hub| hub.attributes(id)["brightness"].clone();

    hub.call("light.turn_on", id, json!({ "brightness": 128 }))
        .await?;
    // First how bright, so that it does not go on as it was. Then on: a light
    // can be set not to go on by itself when it is dimmed (`SetOption20`).
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/Dimmer", "50"));
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "1"));
    hub.until("half as bright", |hub| brightness(hub) == json!(128))
        .await?;
    assert_eq!(hub.state(id).as_deref(), Some("on"));

    hub.call("light.turn_on", id, json!({ "brightness_pct": 30 }))
        .await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/Dimmer", "30"));
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "1"));
    hub.until("less bright", |hub| brightness(hub) == json!(76))
        .await?;

    // As the lamp likes.
    hub.call("light.toggle", id, json!({})).await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "0"));
    hub.until_it_is(id, "off").await?;
    hub.call("light.turn_on", id, json!({})).await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "1"));
    hub.until_it_is(id, "on").await?;
    assert_eq!(brightness(&hub), json!(76));
    assert_eq!(lamp.commands_so_far(), []);
    hub.stop().await
}

#[tokio::test]
async fn each_output_hears_only_what_is_meant_for_it() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let fan = Device {
        light: light(&json!({ "Dimmer": 40 })).light,
        output_names: vec!["Fan".to_owned(), "Fan light".to_owned()],
        ..wall_switch()
    };
    let mut fan = fan.plug_in(&hub).await?;
    hub.until_it_is("switch.fan", "off").await?;
    hub.until_it_is("light.fan_light", "on").await?;
    hub.call("homeassistant.turn_on", "switch.fan", json!({}))
        .await?;
    assert_eq!(fan.command().await?, heard("cmnd/wall/POWER1", "1"));
    hub.until_it_is("switch.fan", "on").await?;
    hub.call("light.turn_off", "light.fan_light", json!({}))
        .await?;
    assert_eq!(fan.command().await?, heard("cmnd/wall/POWER2", "0"));
    hub.until_it_is("light.fan_light", "off").await?;
    assert_eq!(hub.state("switch.fan").as_deref(), Some("on"));
    hub.stop().await
}

/// Such a device is a light for as long as it is connected.
#[tokio::test]
async fn a_light_that_cannot_be_dimmed_takes_no_notice_of_the_brightness() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = light(&json!({ "Dimmer": 20 })).plug_in(&hub).await?;
    let id = "light.reading_lamp";
    hub.until_it_is(id, "off").await?;
    // Its next report has no brightness in it any more.
    let report = json!({ "Uptime": "0T00:10:00", "POWER": "ON" });
    lamp.says("tele/lamp/STATE", &report.to_string())?;
    hub.until_it_is(id, "on").await?;
    let on_or_off = json!({ "supported_color_modes": ["onoff"], "color_mode": "onoff" });
    assert_eq!(hub.attributes(id), on_or_off);
    hub.call("light.turn_on", id, json!({ "brightness": 128 }))
        .await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "1"));
    hub.call("light.turn_off", id, json!({})).await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "0"));
    hub.stop().await
}

/// The light has the last output, and more of them can turn up. How bright the
/// light is to be is not said to the output before it.
#[tokio::test]
async fn an_output_that_is_not_the_light_any_more_is_not_dimmed() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = light(&json!({ "Dimmer": 20 })).plug_in(&hub).await?;
    let id = "light.reading_lamp";
    hub.until_it_is(id, "off").await?;
    let report = json!({
        "Uptime": "0T00:10:00", "POWER1": "ON", "POWER2": "ON", "Dimmer": 20,
    });
    lamp.says("tele/lamp/STATE", &report.to_string())?;
    hub.until_it_is(id, "on").await?;
    hub.call("light.turn_on", id, json!({ "brightness": 128 }))
        .await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "1"));
    hub.stop().await
}

#[tokio::test]
async fn whoever_wants_something_of_a_lamp_nobody_reaches_is_told_so() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    let id = "switch.reading_lamp";
    hub.until_it_is(id, "off").await?;
    // It leaves with a goodbye, so the home has not noticed yet.
    lamp.leaves().await?;
    let error = hub.call("switch.turn_on", id, json!({})).await;
    let error = error.err().ok_or("there was a lamp")?.to_string();
    assert_eq!(
        error,
        "switch.reading_lamp: the device cannot be reached: it is not connected to your home"
    );
    assert_eq!(hub.state(id).as_deref(), Some("off"));
    hub.stop().await
}

/// Somebody has asked and does not wait any longer: a page that was closed, an
/// automation that ended with the home. The lamp must not go on after that.
#[tokio::test]
async fn an_order_that_nobody_waits_for_any_more_is_not_carried_out() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = lamp().plug_in(&hub).await?;
    let id = "switch.reading_lamp";
    hub.until_it_is(id, "off").await?;
    lamp.commands_so_far();
    // The test has one thread: the adapter has its turn after this.
    let asked = hub.call("switch.turn_on", id, json!({})).now_or_never();
    assert!(asked.is_none(), "the lamp cannot have answered: {asked:?}");
    hub.call("switch.turn_off", id, json!({})).await?;
    assert_eq!(lamp.command().await?, heard("cmnd/lamp/POWER1", "0"));
    assert_eq!(lamp.commands_so_far(), []);
    hub.stop().await
}

/// It has just come back and has said who it is, and not yet what it has. That
/// is known from before.
#[tokio::test]
async fn a_lamp_can_be_switched_as_soon_as_it_is_back() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let fan = Device {
        light: light(&json!({ "Dimmer": 40 })).light,
        output_names: vec!["Fan".to_owned(), "Fan light".to_owned()],
        is_kept: false,
        ..wall_switch()
    };
    let fan = fan.plug_in(&hub).await?;
    hub.until_it_is("light.fan_light", "on").await?;
    let mut fan = fan.unplug().await?;
    hub.until_it_is("light.fan_light", "unavailable").await?;
    fan.is_taciturn = true;
    let mut fan = fan.plug_in(&hub).await?;
    hub.until_it_is("light.fan_light", "on").await?;
    hub.call(
        "light.turn_on",
        "light.fan_light",
        json!({ "brightness": 255 }),
    )
    .await?;
    assert_eq!(fan.command().await?, heard("cmnd/wall/Dimmer", "100"));
    assert_eq!(fan.command().await?, heard("cmnd/wall/POWER2", "1"));
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! How much there is room for. Whoever may speak to the broker can announce
//! things, and one of them does not take the home from the others.

use crate::support::{Changes, Hub, Scratch, TestResult, Watch, plug_in};
use cave_home_mqtt_discovery::{MAX_DEVICES, MAX_ENTITIES_OF_A_DEVICE};
use serde_json::{Value, json};
use std::time::Duration;

fn sensor(number: usize, device: &str) -> Value {
    json!({
        "state_topic": format!("many/{number}"), "name": format!("Value {number}"),
        "unique_id": format!("{device}-{number}"),
        "device": { "identifiers": [device], "name": device },
    })
}

#[tokio::test]
async fn ten_thousand_announcements_of_one_device_leave_room_for_the_others() -> TestResult {
    let scratch = Scratch::new()?;
    // The broker keeps the last word of 10 000 topics, and here of all these.
    let server = crate::support::broker().with_max_retained_messages(20_000);
    let hub = Hub::start_on(&scratch, server.into()).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    let loud = hub.device("loud").await?;
    let watch = Watch::start();
    for number in 0..10_000 {
        let topic = format!("homeassistant/sensor/loud/{number}/config");
        loud.say_for_later(&topic, sensor(number, "loud")).await?;
    }
    // Everybody else is heard behind it, and a lamp is switched before that.
    hub.call(
        "light.turn_on",
        json!({ "entity_id": "light.hall_reading" }),
    )
    .await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"ON"}"#);
    drop(plug_in(&hub, "kitchen").await?);
    let of_the_loud = hub.ids().len() - 2;
    assert_eq!(of_the_loud, MAX_ENTITIES_OF_A_DEVICE);
    // As many as there is room for work, too.
    loud.say("many/0", "here").await?;
    hub.until_it_is("sensor.loud_value_0", "here").await?;
    assert!(watch.time() < Duration::from_secs(50), "{:?}", watch.time());
    // When one goes there is room for another one.
    loud.say_for_later("homeassistant/sensor/loud/0/config", "")
        .await?;
    hub.until_it_is_gone("sensor.loud_value_0").await?;
    let topic = "homeassistant/sensor/loud/9999/config";
    loud.say(topic, sensor(9999, "loud")).await?;
    hub.until("another one is there", |hub| {
        hub.state("sensor.loud_value_9999").is_some()
    })
    .await?;
    hub.stop().await
}

/// What the home knows from before has its place, whatever comes first after a
/// restart.
#[tokio::test]
async fn a_home_that_is_full_keeps_what_it_has() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    drop(plug_in(&hub, "reading").await?);
    hub.stop().await?;
    let hub = Hub::start(&scratch).await?;
    let loud = hub.device("loud").await?;
    for number in 0..600 {
        let topic = format!("homeassistant/sensor/{number}/config");
        let says = sensor(number, &format!("device {number}"));
        loud.say(&topic, says).await?;
    }
    drop(plug_in(&hub, "reading").await?);
    assert_eq!(hub.home.devices().list().len(), MAX_DEVICES + 1);
    // One that nobody knows yet has to wait.
    let plug = json!({
        "command_topic": "a", "name": "Plug", "unique_id": "plug",
        "device": { "identifiers": "plug" },
    });
    loud.say("homeassistant/switch/plug/config", &plug).await?;
    for number in 0..2 {
        loud.say(&format!("homeassistant/sensor/{number}/config"), "")
            .await?;
    }
    hub.until_it_is_gone("sensor.device_1_value_1").await?;
    assert_eq!(hub.state("switch.plug"), None);
    loud.say("homeassistant/switch/plug/config", &plug).await?;
    hub.until_it_is("switch.plug", "unknown").await?;
    hub.stop().await
}

/// A sensor that speaks all the time does not keep the home busy with it. Its
/// last word counts.
#[tokio::test(start_paused = true)]
async fn the_home_is_told_so_often_and_hears_the_last_word() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let loud = hub.device("loud").await?;
    loud.say("homeassistant/sensor/a/config", sensor(1, "loud"))
        .await?;
    hub.until_it_is("sensor.loud_value_1", "unknown").await?;
    let mut changes = Changes::of(&hub.home, "state_changed");
    for number in 1..=1000 {
        loud.say("many/1", number).await?;
    }
    hub.until_it_is("sensor.loud_value_1", "1000").await?;
    let count = changes.so_far("sensor.loud_value_1").len();
    assert!((2..=40).contains(&count), "{count} times");
    // After a while it is heard at once again.
    tokio::time::sleep(Duration::from_secs(10)).await;
    for number in 1..=5 {
        loud.say("many/1", number).await?;
    }
    hub.until_it_is("sensor.loud_value_1", "5").await?;
    let states = changes.so_far("sensor.loud_value_1");
    assert_eq!(states, ["1", "2", "3", "4", "5"]);
    hub.stop().await
}

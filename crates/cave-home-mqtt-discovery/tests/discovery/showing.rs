// SPDX-License-Identifier: Apache-2.0
//! A device that introduces itself is in the home, under its name and in its
//! room.

use crate::support::{Changes, Hub, Scratch, TestResult, lamp, place, plug_in};
use cave_home_mqtt_discovery::Settings;
use serde_json::json;

#[tokio::test]
async fn a_lamp_that_introduces_itself_is_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = plug_in(&hub, "reading").await?;
    assert_eq!(hub.ids(), ["light.hall_reading"]);
    assert_eq!(
        hub.attribute("light.hall_reading", "friendly_name"),
        "reading"
    );
    let entity = hub
        .home
        .entities()
        .get("light.hall_reading")
        .ok_or("no entity")?;
    assert_eq!(
        (&*entity.platform, &*entity.unique_id),
        ("mqtt", "reading-light")
    );
    let room = hub.home.entities().area_of("light.hall_reading");
    assert_eq!(room.map(|room| room.name).as_deref(), Some("Hall"));
    let device = hub
        .home
        .devices()
        .get(&entity.device_id.ok_or("no device")?);
    let device = device.ok_or("no device")?;
    assert_eq!(
        device.identifiers,
        [("mqtt".to_owned(), "reading".to_owned())].into()
    );
    assert_eq!(device.manufacturer.as_deref(), Some("Example"));
    assert_eq!(device.model.as_deref(), Some("Lamp"));

    lamp.say("reading/state", json!({ "state": "ON", "brightness": 77 }))
        .await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    assert_eq!(hub.attribute("light.hall_reading", "brightness"), 77);
    hub.stop().await
}

/// A device can say how it is before it says what it is.
#[tokio::test]
async fn what_the_broker_has_kept_counts_whenever_it_was_said() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let device = hub.device("reading").await?;
    device
        .say_for_later("reading/state", json!({ "state": "ON", "brightness": 5 }))
        .await?;
    device.say_for_later("reading/there", "online").await?;
    device
        .say_for_later(&place("reading"), lamp("reading"))
        .await?;
    hub.listen().await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    hub.stop().await
}

/// Several things often read one topic. One that comes later hears what was
/// kept there, and the others do not hear it a second time.
#[tokio::test]
async fn a_second_thing_on_the_same_topic_hears_what_was_kept() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("meter").await?;
    device
        .say_for_later("meter", json!({ "t": 21, "h": 40 }))
        .await?;
    let event = json!({
        "state_topic": "meter", "name": "Warmth", "value_template": "{{ value_json.t }}",
        "expire_after": 1000,
    });
    device.say("homeassistant/sensor/t/config", event).await?;
    hub.until_it_is("sensor.warmth", "21").await?;
    let mut told = Changes::of(&hub.home, "state_reported");
    let humidity = json!({
        "state_topic": "meter", "name": "Humidity", "value_template": "{{ value_json.h }}",
    });
    device
        .say("homeassistant/sensor/h/config", humidity)
        .await?;
    hub.until_it_is("sensor.humidity", "40").await?;
    device.say("meter", json!({ "t": 22, "h": 41 })).await?;
    hub.until_it_is("sensor.warmth", "22").await?;
    hub.until_it_is("sensor.humidity", "41").await?;
    assert_eq!(told.so_far("sensor.warmth"), [] as [&str; 0]);
    hub.stop().await
}

#[tokio::test]
async fn a_device_with_several_parts_comes_in_one_message() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("station").await?;
    let topic = "homeassistant/device/station/config";
    let parts = |parts| {
        json!({
            "device": { "identifiers": "station", "name": "Station" },
            "origin": { "name": "tool" },
            "state_topic": "station",
            "components": parts,
        })
    };
    let warmth = json!({
        "platform": "sensor", "unique_id": "s1", "device_class": "temperature",
        "unit_of_measurement": "°C", "value_template": "{{ value_json.t }}",
    });
    let rain = json!({
        "platform": "binary_sensor", "unique_id": "s2", "name": "Rain",
        "value_template": "{{ 'ON' if value_json.r > 0 else 'OFF' }}",
    });
    device
        .say(topic, parts(json!({ "t": warmth, "r": rain })))
        .await?;
    hub.until("both are there", |hub| hub.ids().len() == 2)
        .await?;
    device.say("station", json!({ "t": 3.5, "r": 2 })).await?;
    hub.until_it_is("binary_sensor.station_rain", "on").await?;
    hub.until_it_is("sensor.station_temperature", "3.5").await?;
    assert_eq!(hub.home.devices().list().len(), 1);
    // Half of what it says is not taken for the other half.
    device.say("station", json!({ "t": 4 })).await?;
    hub.until_it_is("sensor.station_temperature", "4").await?;
    assert_eq!(
        hub.state("binary_sensor.station_rain").as_deref(),
        Some("on")
    );
    // A part that is only named is gone. One that is not named stays.
    device
        .say(
            topic,
            parts(json!({ "r": { "platform": "binary_sensor" } })),
        )
        .await?;
    hub.until_it_is_gone("binary_sensor.station_rain").await?;
    assert_eq!(hub.ids(), ["sensor.station_temperature"]);
    device.say(topic, "").await?;
    hub.until_it_is_gone("sensor.station_temperature").await?;
    assert_eq!(hub.home.devices().list().len(), 0);
    hub.stop().await
}

/// The same thing is announced by another program in another way. It is still
/// the same thing, and what the household has decided about it stays.
#[tokio::test]
async fn a_thing_can_move_to_another_announcement() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = plug_in(&hub, "reading").await?;
    hub.home
        .entities()
        .rename("light.hall_reading", Some("Moon"))?;
    device
        .say_for_later(&place("reading"), json!({ "migrate_discovery": true }))
        .await?;
    hub.until_it_is("light.hall_reading", "unavailable").await?;
    let mut part = lamp("reading");
    part["platform"] = json!("light");
    let whole = json!({
        "device": part["device"].clone(), "origin": { "name": "tool" },
        "components": { "light": part },
    });
    device
        .say_for_later("homeassistant/device/reading/config", whole)
        .await?;
    hub.until_it_is("light.hall_reading", "off").await?;
    // The first place is cleared, which is none of its business any more.
    device.say_for_later(&place("reading"), "").await?;
    device
        .say("reading/state", json!({ "state": "ON" }))
        .await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    assert_eq!(hub.ids(), ["light.hall_reading"]);
    assert_eq!(hub.attribute("light.hall_reading", "friendly_name"), "Moon");
    hub.stop().await
}

#[tokio::test]
async fn the_hub_says_that_it_is_there_after_it_has_listened() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let mut device = hub.device("reading").await?;
    device.listen("homeassistant/status").await?;
    device.listen("house/status").await?;
    hub.listen().await?;
    let hello = ("homeassistant/status".to_owned(), "online".to_owned());
    assert_eq!(device.hear().await?, hello);
    // Now it introduces itself, as many devices do.
    device.say(&place("reading"), lamp("reading")).await?;
    device.say("reading/there", "online").await?;
    hub.until("it is there", |hub| hub.ids().len() == 1).await?;
    hub.stop_listening().await?;
    assert_eq!(device.hear().await?.1, "offline");

    // A household can have other topics.
    hub.listen_with(Settings {
        prefix: "house/new".to_owned(),
        status_topic: "house/status".to_owned(),
        locks: Some(true),
        ..Settings::default()
    })
    .await?;
    let hello = ("house/status".to_owned(), "online".to_owned());
    assert_eq!(device.hear().await?, hello);
    let plug = json!({ "command_topic": "plug/set", "name": "Plug" });
    device.say("homeassistant/switch/a/config", &plug).await?;
    device.say("house/new/switch/b/config", &plug).await?;
    hub.until("the plug is there", |hub| hub.ids().len() == 2)
        .await?;
    device.say("house/new/switch/b/config", "").await?;
    hub.until_it_is_gone("switch.plug").await?;
    hub.stop().await
}

#[tokio::test]
async fn settings_that_are_no_topics_are_an_error() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    for (prefix, status) in [("a/+", "b"), ("", "b"), ("a", "b/#")] {
        let settings = Settings {
            prefix: prefix.to_owned(),
            status_topic: status.to_owned(),
            locks: Some(true),
            ..Settings::default()
        };
        assert!(
            hub.listen_with(settings).await.is_err(),
            "{prefix} {status}"
        );
    }
    hub.listen().await?;
    hub.stop().await
}

/// The broker begins with the hub, and most devices are there a little later.
#[tokio::test]
async fn a_device_that_comes_later_hears_that_the_hub_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    drop(plug_in(&hub, "reading").await?);
    let mut late = hub.device("late").await?;
    late.listen("homeassistant/status").await?;
    assert_eq!(late.hear().await?.1, "online");
    hub.stop_listening().await?;
    let mut later = hub.device("later").await?;
    later.listen("homeassistant/status").await?;
    assert_eq!(later.hear().await?.1, "offline");
    hub.listen().await?;
    hub.stop().await
}

/// What a thing listens to can be where others introduce themselves.
#[tokio::test]
async fn a_thing_that_goes_does_not_keep_others_from_coming() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("odd").await?;
    let odd = json!({ "state_topic": "homeassistant/light/+/config", "name": "Odd" });
    let topic = "homeassistant/sensor/odd/config";
    device.say(topic, odd).await?;
    hub.until_it_is("sensor.odd", "unknown").await?;
    device.say(topic, "").await?;
    hub.until_it_is_gone("sensor.odd").await?;
    drop(plug_in(&hub, "reading").await?);
    hub.stop().await
}

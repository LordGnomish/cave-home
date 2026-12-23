// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device, from the call of a service to the message.

use crate::support::{Device, Hub, Scratch, TestError, TestResult, plug_in};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_mqtt_discovery::{AskError, Color, LightWish, Wish};
use serde_json::{Value, json};
use std::task::{Context, Waker};

#[tokio::test]
async fn a_lamp_is_switched_by_the_services_of_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    let data = json!({ "entity_id": "light.reading", "brightness": 128 });
    hub.call("light.turn_on", data).await?;
    let told = (
        "reading/set".to_owned(),
        r#"{"state":"ON","brightness":128}"#.to_owned(),
    );
    assert_eq!(lamp.hear().await?, told);
    // It is on when it says so.
    assert_eq!(hub.state("light.reading").as_deref(), Some("off"));
    lamp.say("reading/state", json!({ "state": "ON", "brightness": 128 }))
        .await?;
    hub.until_it_is("light.reading", "on").await?;
    let data = json!({ "entity_id": "light.reading" });
    hub.call("homeassistant.toggle", data).await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"OFF"}"#);
    hub.stop().await
}

/// The home has no colors yet, and the lamp has.
#[tokio::test]
async fn a_lamp_can_be_asked_for_more_than_the_home_knows() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut device = plug_in(&hub, "reading").await?;
    let mut colored = crate::support::lamp("reading");
    colored["supported_color_modes"] = json!(["color_temp", "hs"]);
    device
        .say(&crate::support::place("reading"), colored)
        .await?;
    hub.until("it has colors", |hub| {
        hub.attribute("light.reading", "supported_color_modes") == json!(["color_temp", "hs"])
    })
    .await?;
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    let warm = Wish::TurnOn(LightWish {
        kelvin: Some(2700),
        ..LightWish::default()
    });
    adapter.ask("light.reading", warm).await?;
    assert_eq!(device.hear().await?.1, r#"{"state":"ON","color_temp":370}"#);
    let with = |color| {
        Wish::TurnOn(LightWish {
            color: Some(color),
            ..LightWish::default()
        })
    };
    adapter
        .ask("light.reading", with(Color::Hs([30.0, 50.5])))
        .await?;
    let told = r#"{"state":"ON","color":{"h":30.0,"s":50.5}}"#;
    assert_eq!(device.hear().await?.1, told);
    let refused = adapter.ask("light.reading", with(Color::Rgb([1, 2, 3])));
    assert_eq!(refused.await, Err(AskError::NotSupported));
    let nobody = adapter.ask("light.moon", Wish::Toggle).await;
    assert_eq!(nobody, Err(AskError::NoEntity("light.moon".to_owned())));
    hub.stop().await
}

/// A device at `topic` for everything, with the things of a room.
async fn room(hub: &Hub) -> Result<Device, TestError> {
    let device = hub.device("room").await?;
    device.listen("told/#").await?;
    let things = [
        (
            "cover",
            "Blind",
            json!({ "position_topic": "p", "set_position_topic": "told/p" }),
        ),
        ("cover", "Shutter", json!({ "state_topic": "s" })),
        ("lock", "Door", json!({ "state_topic": "l" })),
        (
            "climate",
            "Heating",
            json!({ "temperature_command_topic": "told/t", "temperature_state_topic": "t" }),
        ),
        ("button", "Bell", json!({})),
        ("number", "Level", json!({ "state_topic": "n", "max": 10 })),
        (
            "select",
            "Mode",
            json!({ "state_topic": "m", "options": ["a", "b"] }),
        ),
    ];
    let count = things.len();
    for (domain, name, mut says) in things {
        says["name"] = json!(name);
        let small = name.to_lowercase();
        if domain != "climate" {
            says["command_topic"] = json!(format!("told/{small}"));
        }
        device
            .say(&format!("homeassistant/{domain}/{small}/config"), says)
            .await?;
    }
    hub.until("everything is there", |hub| {
        let ids = hub.ids();
        ids.len() == count && ids.iter().all(|id| hub.state(id).is_some())
    })
    .await?;
    Ok(device)
}

#[tokio::test]
async fn everything_in_a_room_has_its_services() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut device = room(&hub).await?;
    let calls = [
        (
            "cover.open_cover",
            json!({ "entity_id": "cover.blind" }),
            "blind",
            "OPEN",
        ),
        (
            "cover.stop_cover",
            json!({ "entity_id": "cover.shutter" }),
            "shutter",
            "STOP",
        ),
        (
            "cover.set_cover_position",
            json!({ "entity_id": ["cover.blind"], "position": 30 }),
            "p",
            "30",
        ),
        (
            "lock.lock",
            json!({ "entity_id": "Lock.Door" }),
            "door",
            "LOCK",
        ),
        (
            "climate.set_temperature",
            json!({ "entity_id": "climate.heating", "temperature": 21.5 }),
            "t",
            "21.5",
        ),
        (
            "button.press",
            json!({ "entity_id": "button.bell" }),
            "bell",
            "PRESS",
        ),
        (
            "number.set_value",
            json!({ "entity_id": "number.level", "value": "7" }),
            "level",
            "7",
        ),
        (
            "select.select_option",
            json!({ "entity_id": "select.mode", "option": "b" }),
            "mode",
            "b",
        ),
    ];
    for (service, data, topic, payload) in calls {
        hub.call(service, data).await?;
        let told = (format!("told/{topic}"), payload.to_owned());
        assert_eq!(device.hear().await?, told, "{service}");
    }
    // Several at once, in one text or as all there are.
    let both = json!({ "entity_id": "cover.blind, cover.shutter" });
    hub.call("cover.close_cover", both).await?;
    let mut topics = [device.hear().await?.0, device.hear().await?.0];
    topics.sort();
    assert_eq!(topics, ["told/blind", "told/shutter"]);
    hub.call("cover.open_cover", json!({ "entity_id": "all" }))
        .await?;
    device.hear().await?;
    device.hear().await?;
    hub.stop().await
}

#[tokio::test]
async fn a_call_that_is_none_is_an_error_and_nobody_hears_of_it() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut device = room(&hub).await?;
    let blind = |more: Value| {
        let mut data = json!({ "entity_id": "cover.blind" });
        if let (Some(data), Some(more)) = (data.as_object_mut(), more.as_object()) {
            data.extend(more.clone());
        }
        data
    };
    let calls = [
        ("cover.open_cover", json!({}), "needs an `entity_id`"),
        (
            "cover.open_cover",
            json!({ "entity_id": "blind" }),
            "needs an `entity_id`",
        ),
        (
            "cover.open_cover",
            json!({ "entity_id": 5 }),
            "needs an `entity_id`",
        ),
        (
            "cover.open_cover",
            blind(json!({ "fast": true })),
            "does not take `fast`",
        ),
        (
            "cover.set_cover_position",
            blind(json!({})),
            "needs a `position`",
        ),
        (
            "cover.set_cover_position",
            blind(json!({ "position": 101 })),
            "takes a number",
        ),
        ("cover.open_cover_tilt", blind(json!({})), "cannot do that"),
        (
            "number.set_value",
            json!({ "entity_id": "number.level", "value": 11 }),
            "does not have this value",
        ),
        (
            "select.select_option",
            json!({ "entity_id": "select.mode", "option": "c" }),
            "does not have this value",
        ),
    ];
    for (service, data, reason) in calls {
        let error = hub.refused(service, data).await?;
        assert!(error.contains(reason), "{service}: {error}");
    }
    // Of several, those that can do it do it.
    let error = hub
        .refused(
            "cover.set_cover_position",
            json!({ "entity_id": "all", "position": 5 }),
        )
        .await?;
    assert_eq!(error, "cover.shutter: the device cannot do that");
    assert_eq!(device.hear().await?, ("told/p".to_owned(), "5".to_owned()));
    // One of another domain, and one that is not there, are left out.
    let others = json!({ "entity_id": ["cover.moon", "lock.door", "cover.blind"] });
    hub.call("cover.close_cover", others).await?;
    assert_eq!(device.hear().await?.0, "told/blind");
    hub.stop().await
}

#[tokio::test]
async fn a_device_nobody_reaches_is_an_error() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = plug_in(&hub, "reading").await?;
    // It has said that it is there, and does not listen.
    drop(lamp);
    let data = json!({ "entity_id": "light.reading" });
    let error = hub.refused("light.turn_on", data).await?;
    assert_eq!(
        error,
        "light.reading: the device cannot be reached: it is not connected to your home"
    );
    // Where the home assumes how a thing is, it assumes nothing then.
    let device = hub.device("plug").await?;
    let plug = json!({ "command_topic": "nobody", "name": "Plug" });
    device.say("homeassistant/switch/plug/config", plug).await?;
    hub.until_it_is("switch.plug", "unknown").await?;
    let data = json!({ "entity_id": "switch.plug" });
    hub.refused("switch.turn_on", data.clone()).await?;
    assert_eq!(hub.state("switch.plug").as_deref(), Some("unknown"));
    // Somebody listens now.
    device.listen("nobody").await?;
    hub.call("switch.turn_on", data).await?;
    assert_eq!(hub.state("switch.plug").as_deref(), Some("on"));
    // One that says it is away is not asked.
    device
        .say(
            "homeassistant/lock/door/config",
            json!({ "command_topic": "nobody", "name": "Door", "availability_topic": "there" }),
        )
        .await?;
    hub.until_it_is("lock.door", "unavailable").await?;
    hub.call("lock.lock", json!({ "entity_id": "lock.door" }))
        .await?;
    assert_eq!(hub.state("lock.door").as_deref(), Some("unavailable"));
    hub.stop().await
}

#[tokio::test]
async fn one_that_is_not_reached_does_not_keep_the_others_waiting() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut door = hub.device("doors").await?;
    door.listen("back").await?;
    for name in ["front", "back"] {
        let says = json!({ "command_topic": name, "name": name });
        let topic = format!("homeassistant/lock/{name}/config");
        door.say(&topic, says).await?;
        hub.until_it_is(&format!("lock.{name}"), "unlocked").await?;
    }
    let both = json!({ "entity_id": ["lock.front", "lock.back"] });
    let error = hub.refused("lock.lock", both).await?;
    assert!(
        error.contains("lock.front: the device cannot be"),
        "{error}"
    );
    assert!(!error.contains("lock.back"), "{error}");
    assert_eq!(door.hear().await?, ("back".to_owned(), "LOCK".to_owned()));
    assert_eq!(hub.state("lock.front").as_deref(), Some("unlocked"));
    assert_eq!(hub.state("lock.back").as_deref(), Some("locked"));
    hub.stop().await
}

/// The adapter has one thread with the test here, and has its turn after
/// somebody has given up.
#[tokio::test]
async fn what_nobody_waits_for_any_more_is_not_done() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    let on = adapter.ask("light.reading", Wish::TurnOn(LightWish::default()));
    let mut on = Box::pin(on);
    let begun = on.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    assert!(begun.is_pending(), "{begun:?}");
    drop(on);
    adapter
        .ask("light.reading", Wish::TurnOff { transition: None })
        .await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"OFF"}"#);
    // Nobody at all is a call that has nothing to do.
    for whom in ["none", "all"] {
        let whom = json!({ "entity_id": whom });
        hub.call("cover.open_cover", whom).await?;
    }
    hub.stop().await
}

/// A command that is to be kept is there for the device when it comes back.
#[tokio::test]
async fn a_command_that_is_kept_needs_nobody_who_listens() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut device = hub.device("plug").await?;
    let plug = json!({ "command_topic": "plug/set", "name": "Plug", "retain": true });
    device.say("homeassistant/switch/plug/config", plug).await?;
    hub.until_it_is("switch.plug", "unknown").await?;
    hub.call("switch.turn_on", json!({ "entity_id": "switch.plug" }))
        .await?;
    device.listen("plug/set").await?;
    assert_eq!(device.hear().await?.1, "ON");
    hub.stop().await
}

/// A part of the program that has these services itself keeps them.
#[tokio::test]
async fn services_the_home_has_already_stay_as_they_are() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let own = service_handler(|_| async { Ok(Some(json!("its own"))) });
    let response = SupportsResponse::Optional;
    let services = hub.home.services().clone();
    services.register("cover", "open_cover", own, None, response);
    hub.listen().await?;
    let answer = services
        .call("cover", "open_cover", None, None, true)
        .await?;
    assert_eq!(answer, Some(json!("its own")));
    assert!(services.has_service("cover", "close_cover"));
    hub.stop_listening().await?;
    assert!(services.has_service("cover", "open_cover"));
    assert!(!services.has_service("cover", "close_cover"));
    assert!(services.has_service("light", "turn_on"));
    hub.listen().await?;
    hub.stop().await
}

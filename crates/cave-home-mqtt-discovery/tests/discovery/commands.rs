// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device, from the call of a service to the message.

use crate::support::{Device, Hub, Scratch, TestError, TestResult, plug_in};
use cave_home_mqtt_discovery::{Owners, Settings};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Waker};

#[tokio::test]
async fn a_lamp_is_switched_by_the_services_of_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    let data = json!({ "entity_id": "light.hall_reading", "brightness": 128 });
    hub.call("light.turn_on", data).await?;
    let told = (
        "reading/set".to_owned(),
        r#"{"state":"ON","brightness":128}"#.to_owned(),
    );
    assert_eq!(lamp.hear().await?, told);
    // It is on when it says so.
    assert_eq!(hub.state("light.hall_reading").as_deref(), Some("off"));
    lamp.say("reading/state", json!({ "state": "ON", "brightness": 128 }))
        .await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    let data = json!({ "entity_id": "light.hall_reading" });
    hub.call("homeassistant.toggle", data).await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"OFF"}"#);
    hub.stop().await
}

/// The home converts a color into one the lamp has.
#[tokio::test]
async fn the_services_of_the_home_have_colors_and_effects() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut device = plug_in(&hub, "reading").await?;
    let mut colored = crate::support::lamp("reading");
    colored["supported_color_modes"] = json!(["color_temp", "rgbw", "white"]);
    colored["effect"] = json!(true);
    colored["effect_list"] = json!(["rainbow"]);
    let place = crate::support::place("reading");
    device.say(&place, &colored).await?;
    hub.until("it has colors", |hub| {
        hub.attribute("light.hall_reading", "effect_list") == json!(["rainbow"])
    })
    .await?;
    let calls = [
        (
            "turn_on",
            json!({ "color_temp_kelvin": 4000, "transition": 1.5 }),
            r#"{"state":"ON","transition":1.5,"color_temp":250}"#,
        ),
        (
            "turn_on",
            json!({ "rgbw_color": [1, 2, 3, 4], "brightness": 9 }),
            r#"{"state":"ON","color":{"r":1,"g":2,"b":3,"w":4},"brightness":9}"#,
        ),
        (
            "turn_on",
            json!({ "hs_color": [0, 100] }),
            r#"{"state":"ON","color":{"r":255,"g":0,"b":0,"w":0}}"#,
        ),
        (
            "turn_on",
            json!({ "white": 51 }),
            r#"{"state":"ON","white":51}"#,
        ),
        (
            "turn_on",
            json!({ "effect": "rainbow", "flash": "long" }),
            r#"{"state":"ON","flash":10,"effect":"rainbow"}"#,
        ),
        (
            "turn_off",
            json!({ "transition": 2, "flash": "short" }),
            r#"{"state":"OFF","transition":2.0,"flash":2}"#,
        ),
    ];
    for (service, mut data, told) in calls {
        data["entity_id"] = json!("light.hall_reading");
        hub.call(&format!("light.{service}"), data).await?;
        assert_eq!(device.hear().await?.1, told);
    }
    for (mode, data, told) in [
        (
            "hs",
            json!({ "rgb_color": [0, 0, 255] }),
            r#"{"h":240.0,"s":100.0}"#,
        ),
        (
            "xy",
            json!({ "xy_color": [0.25, 0.5] }),
            r#"{"x":0.25,"y":0.5}"#,
        ),
        (
            "rgb",
            json!({ "rgb_color": [7, 8, 9] }),
            r#"{"r":7,"g":8,"b":9}"#,
        ),
        (
            "rgbww",
            json!({ "rgbww_color": [5, 6, 7, 8, 9] }),
            r#"{"r":5,"g":6,"b":7,"c":8,"w":9}"#,
        ),
    ] {
        colored["supported_color_modes"] = json!([mode]);
        device.say(&place, &colored).await?;
        hub.until("it has other colors", |hub| {
            hub.attribute("light.hall_reading", "supported_color_modes") == json!([mode])
        })
        .await?;
        let mut data = data;
        data["entity_id"] = json!("light.hall_reading");
        hub.call("light.turn_on", data).await?;
        let told = format!(r#"{{"state":"ON","color":{told}}}"#);
        assert_eq!(device.hear().await?.1, told);
    }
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
        ("cover.open_cover_tilt", blind(json!({})), "cannot do that"),
        (
            "cover.set_cover_position",
            blind(json!({ "position": 101 })),
            "`position`",
        ),
        (
            "lock.open",
            json!({ "entity_id": "lock.door" }),
            "cannot do that",
        ),
        (
            "number.set_value",
            json!({ "entity_id": "number.level", "value": 11 }),
            "`value`",
        ),
        (
            "select.select_option",
            json!({ "entity_id": "select.mode", "option": "c" }),
            "`option`",
        ),
        (
            "climate.set_temperature",
            json!({ "entity_id": "climate.heating", "temperature": 90 }),
            "`temperature`",
        ),
    ];
    for (service, data, reason) in calls {
        let error = hub.refused(service, data).await?;
        assert!(error.contains(reason), "{service}: {error}");
    }
    // Of all there are, those that can do it do it.
    let all = json!({ "entity_id": "all", "position": 5 });
    hub.call("cover.set_cover_position", all).await?;
    assert_eq!(device.hear().await?, ("told/p".to_owned(), "5".to_owned()));
    let error = hub
        .refused("cover.open_cover_tilt", blind(json!({})))
        .await?;
    assert_eq!(error, "cover.blind: the device cannot do that");
    // One of another domain, and one that is not there, are left out.
    let others = json!({ "entity_id": ["cover.moon", "lock.door", "cover.blind"] });
    hub.call("cover.close_cover", others.clone()).await?;
    assert_eq!(device.hear().await?.0, "told/blind");
    hub.call("lock.lock", others).await?;
    assert_eq!(device.hear().await?.0, "told/door");
    hub.call("lock.unlock", json!({ "entity_id": "all" }))
        .await?;
    assert_eq!(device.hear().await?.1, "UNLOCK");
    hub.stop().await
}

#[tokio::test]
async fn a_device_nobody_reaches_is_an_error() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = plug_in(&hub, "reading").await?;
    // It has said that it is there, and does not listen.
    drop(lamp);
    let data = json!({ "entity_id": "light.hall_reading" });
    let error = hub.refused("light.turn_on", data).await?;
    assert_eq!(
        error,
        "light.hall_reading: the device cannot be reached: it is not connected to your home"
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

/// A lamp that does not listen for its brightness goes on all the same.
#[tokio::test]
async fn a_device_that_hears_a_part_of_it_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = hub.device("lamp").await?;
    lamp.listen("set").await?;
    let says = json!({
        "command_topic": "set", "brightness_command_topic": "nobody", "name": "Lamp",
    });
    lamp.say("homeassistant/light/lamp/config", says).await?;
    hub.until_it_is("light.lamp", "unknown").await?;
    let data = json!({ "entity_id": "light.lamp", "brightness": 9 });
    hub.call("light.turn_on", data).await?;
    assert_eq!(lamp.hear().await?.1, "ON");
    assert_eq!(hub.state("light.lamp").as_deref(), Some("on"));
    hub.stop().await
}

/// Whoever wants something does not wait until everybody has heard a message
/// that gives all of them much to do.
#[tokio::test]
async fn an_order_goes_between_two_who_listen() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    let loud = hub.device("loud").await?;
    for number in 0..200 {
        let says = json!({
            "state_topic": "loud", "name": format!("n{number}"),
            "value_template": "{% for a in value_json %}{% if value_json == [a] %}{% endif %}{% endfor %}{{ name }}",
            "device": { "identifiers": "loud" },
        });
        let topic = format!("homeassistant/sensor/n{number}/config");
        loud.say(&topic, says).await?;
    }
    hub.until("all are there", |hub| hub.ids().len() == 201)
        .await?;
    let news = std::sync::Arc::new(tokio::sync::Notify::new());
    let teller = news.clone();
    let _listening = hub.home.bus().async_listen_dyn(
        "state_changed",
        std::sync::Arc::new(move |_: &cave_home_hub::Event| teller.notify_one()),
    );
    loud.say("loud", format!("[{}1]", "1,".repeat(100))).await?;
    news.notified().await;
    let data = json!({ "entity_id": "light.hall_reading" });
    hub.call("light.turn_on", data).await?;
    let has_heard = |id: &String| hub.state(id).is_some_and(|state| state.starts_with('n'));
    let heard = hub.ids().iter().filter(|id| has_heard(id)).count();
    assert!(heard < 100, "{heard}");
    assert_eq!(lamp.hear().await?.1, r#"{"state":"ON"}"#);
    hub.stop().await
}

/// The adapter has one thread with the test here, and has its turn after
/// somebody has given up.
#[tokio::test]
async fn what_nobody_waits_for_any_more_is_not_done() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    let data = json!({ "entity_id": "light.hall_reading" });
    let services = hub.home.services();
    let on = services.call("light", "turn_on", Some(data.clone()), None, false);
    let mut on = Box::pin(on);
    let begun = on.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    assert!(begun.is_pending(), "{begun:?}");
    drop(on);
    hub.call("light.turn_off", data).await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"OFF"}"#);
    // Nobody at all is a call that has nothing to do.
    for whom in ["none", "all"] {
        let whom = json!({ "entity_id": whom });
        hub.call("lock.lock", whom).await?;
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

/// The garage has got a sign-in of its own, which nobody else has. A lamp has
/// introduced itself before that, with a button that leads to the garage.
#[tokio::test]
async fn a_button_leads_to_nobody_who_has_a_sign_in_of_their_own() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, crate::support::broker().into())?;
    let has_its_own = Arc::new(AtomicBool::new(false));
    let is_so = has_its_own.clone();
    let owner = move |topic: &str| {
        let is_garage = topic.split('/').any(|level| level == "garage");
        (is_garage && is_so.load(Ordering::Relaxed)).then(|| "garage".to_owned())
    };
    hub.listen_with(Settings {
        owners: Owners::new(owner),
        ..Settings::default()
    })
    .await?;
    let mut garage = hub.device("garage").await?;
    garage.listen("garage/set").await?;
    let porch = hub.device("porch").await?;
    let switch = |name: &str| json!({ "name": name, "command_topic": "garage/set" });
    porch
        .say("homeassistant/switch/one/config", &switch("One"))
        .await?;
    hub.until("it is there", |hub| hub.ids().len() == 1).await?;
    let one = json!({ "entity_id": "switch.one" });
    hub.call("switch.turn_on", one.clone()).await?;
    assert_eq!(garage.hear().await?.1, "ON");

    has_its_own.store(true, Ordering::Relaxed);
    hub.refused("switch.turn_off", one).await?;
    // And no other one comes, however it names the topic.
    let base = json!({ "~": "garage", "name": "Two", "cmd_t": "~/set" });
    let hears = json!({ "name": "Two", "command_topic": "two/set",
        "availability": [{ "topic": "garage/there" }] });
    for says in [switch("Two"), base, hears] {
        porch.say("homeassistant/switch/two/config", &says).await?;
    }
    garage
        .say("homeassistant/switch/garage/door/config", &switch("Door"))
        .await?;
    hub.until("the door is there", |hub| {
        hub.ids().contains(&"switch.door".to_owned())
    })
    .await?;
    assert!(!hub.ids().contains(&"switch.two".to_owned()));
    let door = json!({ "entity_id": "switch.door" });
    hub.call("switch.turn_on", door).await?;
    // Nothing has come from the other button.
    assert_eq!(garage.hear().await?.1, "ON");
    hub.stop().await
}

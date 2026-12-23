// SPDX-License-Identifier: Apache-2.0
//! Devices that go and come back, a hub that does, and messages that got
//! lost.

use crate::device::{Device, lamp, light, wall_switch};
use crate::support::{Changes, Hub, Scratch, TestResult, broker, within};
use cave_home_hub::{Attributes, Event, NewEntity, RegistryEntry};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::LocalClientError;
use serde_json::json;
use std::sync::Arc;
use tokio::task::coop::unconstrained;

const LAMP: &str = "switch.reading_lamp";

#[tokio::test]
async fn a_lamp_without_power_is_unavailable_and_unknown_until_it_has_said_how_it_is() -> TestResult
{
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = Device {
        outputs: vec![true],
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is(LAMP, "on").await?;
    let mut changes = Changes::of(&hub.home);
    let mut lamp = lamp.unplug().await?;
    hub.until_it_is(LAMP, "unavailable").await?;
    assert_eq!(hub.attributes(LAMP), json!({}));

    // It is dark when it has power again.
    lamp.outputs = vec![false];
    let lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    assert_eq!(changes.so_far(LAMP), ["unavailable", "unknown", "off"]);
    lamp.press(0)?;
    hub.until_it_is(LAMP, "on").await?;

    // The same when nothing has happened to it in the meantime.
    let lamp = lamp.unplug().await?;
    hub.until_it_is(LAMP, "unavailable").await?;
    let _lamp = lamp.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "on").await?;
    let states = changes.so_far(LAMP);
    assert_eq!(states, ["on", "unavailable", "unknown", "on"]);
    hub.stop().await
}

/// It has said goodbye, so the broker does not say that it is gone.
#[tokio::test]
async fn a_lamp_that_is_back_before_anybody_missed_it_is_asked_again() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = light(&json!({ "Dimmer": 40 })).plug_in(&hub).await?;
    let id = "light.reading_lamp";
    hub.until_it_is(id, "off").await?;
    let mut lamp = lamp.leaves().await?;
    assert_eq!(hub.state(id).as_deref(), Some("off"));

    lamp.outputs = vec![true];
    lamp.light = light(&json!({ "Dimmer": 80 })).light;
    lamp.name = "Bedside lamp".to_owned();
    let _lamp = lamp.plug_in(&hub).await?;
    hub.until("what is new", |hub| {
        let state = hub.home.states().get(id);
        state.is_some_and(|state| {
            state.name() == "Bedside lamp"
                && state.state == "on"
                && state.attributes.get("brightness") == Some(&json!(204))
        })
    })
    .await?;
    assert_eq!(hub.ids(), [id]);
    hub.stop().await
}

#[tokio::test]
async fn after_a_restart_of_the_hub_everything_has_the_id_it_had() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let switch = wall_switch().plug_in(&hub).await?;
    let lamp = lamp().plug_in(&hub).await?;
    let known = ["switch.reading_lamp", "switch.sofa", "switch.table"];
    for id in known {
        hub.until(id, |hub| hub.state(id).is_some()).await?;
    }
    let kitchen = hub.home.areas().create("Kitchen")?;
    hub.home.entities().rename(LAMP, Some("Worktop"))?;
    hub.home.entities().set_area(LAMP, Some(&kitchen.id))?;
    let entries = hub.home.entities().list();
    hub.stop().await?;
    let mut switch = switch.unplug().await?;
    let lamp = lamp.unplug().await?;

    // The household has given the switch other names while the hub was off.
    switch.output_names = vec!["Shelf".to_owned(), "Window".to_owned()];
    let hub = Hub::start(&scratch).await?;
    for id in known {
        assert_eq!(hub.state(id).as_deref(), Some("unavailable"), "{id}");
    }
    let _lamp = lamp.plug_in(&hub).await?;
    let _switch = switch.plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    hub.until_it_is("switch.table", "off").await?;
    hub.until_it_is("switch.sofa", "on").await?;
    assert_eq!(hub.ids(), known);
    let names: Vec<String> = known
        .iter()
        .filter_map(|id| hub.home.states().get(id))
        .map(|state| state.name())
        .collect();
    assert_eq!(names, ["Worktop", "Window", "Shelf"]);
    assert_eq!(hub.home.entities().area_of(LAMP), Some(kitchen));
    let unique = |entries: Vec<RegistryEntry>| -> Vec<(String, String)> {
        let entries = entries.into_iter();
        entries
            .map(|entry| (entry.entity_id, entry.unique_id))
            .collect()
    };
    assert_eq!(unique(hub.home.entities().list()), unique(entries));
    hub.stop().await
}

/// The hub was too slow for everything that was said. A lamp can have gone off
/// meanwhile, so all of them are asked again.
#[tokio::test]
async fn after_messages_got_lost_every_device_is_asked_how_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    // Room for some dozens of messages.
    let server = broker().with_max_queued_bytes(64 * 1024);
    let mut hub = Hub::without_adapter(&scratch, server).await?;
    hub.listen().await?;
    let mut lamp = Device {
        outputs: vec![true],
        ..lamp()
    }
    .plug_in(&hub)
    .await?;
    hub.until_it_is(LAMP, "on").await?;
    // It has been asked for everything.
    lamp.commands_so_far();
    let mut ear = hub.listener("cmnd/#").await?;

    // Nobody else has a turn while this is published: the runtime of the test
    // has one thread, and none of these calls has to wait.
    let mut changes = Changes::of(&hub.home);
    let neighbour = hub.server.local_client("neighbour").await?;
    let publisher = neighbour.publisher();
    let much = async {
        for number in 0..1000 {
            let topic = format!("tele/meter{number}/SENSOR");
            publisher.publish(&topic, "{}", QoS::AtMostOnce).await?;
        }
        Ok::<(), LocalClientError>(())
    };
    unconstrained(much).await?;
    lamp.is_asked("Status", "5").await?;
    lamp.is_asked("Status", "11").await?;
    lamp.press(0)?;
    hub.until_it_is(LAMP, "off").await?;
    // One thing after the other, and each of them once.
    for (name, payload) in [
        ("Status", "5"),
        ("DeviceName", ""),
        ("Status", ""),
        ("Status", "11"),
    ] {
        let question = says(&format!("cmnd/lamp/{name}"), payload);
        assert_eq!(ear.next().await?, question);
    }
    // What it said last is shown until it has answered: an automation must not
    // take the answer for a change.
    assert_eq!(changes.so_far(LAMP), ["off"]);
    hub.stop().await
}

/// The hub was held up for a moment, and lost that one device had gone and
/// another one had come.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_messages_got_lost_it_is_known_who_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let server = broker().with_max_queued_bytes(64 * 1024);
    let mut hub = Hub::without_adapter(&scratch, server).await?;
    hub.listen().await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;

    // Somebody in the home takes a long time to hear that the lamp is on.
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    let (sender, mut held_up) = tokio::sync::mpsc::unbounded_channel();
    let wait = std::sync::Mutex::new(wait);
    let slow = move |event: &Event| {
        if event.data["new_state"]["state"] == "on" {
            let _ = sender.send(());
            // Until the other end is gone.
            let _ = wait.lock().map(|wait| wait.recv());
        }
    };
    let listening = hub
        .home
        .bus()
        .async_listen_dyn("state_changed", Arc::new(slow));
    lamp.press(0)?;
    within("the press", held_up.recv()).await?;

    // Meanwhile the lamp goes and the switch comes.
    let mut ear = hub.listener("tele/+/LWT").await?;
    assert_eq!(ear.next().await?, says("tele/lamp/LWT", "Online"));
    let _lamp = lamp.unplug().await?;
    assert_eq!(ear.next().await?, says("tele/lamp/LWT", "Offline"));
    let _switch = wall_switch().plug_in(&hub).await?;
    assert_eq!(ear.next().await?, says("tele/wall/LWT", "Online"));
    let neighbour = hub.server.local_client("neighbour").await?;
    let publisher = neighbour.publisher();
    for number in 0..1000 {
        let topic = format!("tele/meter{number}/SENSOR");
        publisher.publish(&topic, "{}", QoS::AtMostOnce).await?;
    }
    drop(go_on);
    hub.until_it_is(LAMP, "unavailable").await?;
    hub.until_it_is("switch.sofa", "on").await?;
    drop(listening);
    hub.stop().await
}

fn says(topic: &str, payload: &str) -> (String, String) {
    (topic.to_owned(), payload.to_owned())
}

/// Somebody has removed it from the home, and something else has got its name and
/// with it its entity id. It does not speak for that.
#[tokio::test]
async fn a_lamp_that_was_removed_does_not_switch_whoever_has_its_name_now() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    hub.home.remove_entity(LAMP)?;
    let other = hub.home.add(
        NewEntity {
            platform: "other".to_owned(),
            unique_id: "1".to_owned(),
            domain: "switch".to_owned(),
            name: "Reading lamp".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some(LAMP));
    other.report("off", Attributes::new())?;
    // With the first of these it notices, with the second it is in the home
    // again, under another id.
    for _ in ["on", "off", "on"] {
        lamp.press(0)?;
    }
    hub.until_it_is("switch.reading_lamp_2", "on").await?;
    assert_eq!(hub.state(LAMP).as_deref(), Some("off"));
    let _gone = lamp.unplug().await?;
    hub.until_it_is("switch.reading_lamp_2", "unavailable")
        .await?;
    assert_eq!(hub.state(LAMP).as_deref(), Some("off"));
    hub.stop().await
}

/// Somebody has removed it from the home, and it is still there.
#[tokio::test]
async fn a_lamp_that_was_removed_comes_back_when_it_has_something_to_say() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is(LAMP, "off").await?;
    hub.home.remove_entity(LAMP)?;
    assert_eq!(hub.ids(), [""; 0]);
    let _switch = wall_switch().plug_in(&hub).await?;
    hub.until_it_is("switch.table", "off").await?;
    for state in ["on", "off", "on"] {
        lamp.press(0)?;
        if state != "on" {
            hub.until_it_is(LAMP, state).await?;
        }
    }
    hub.until_it_is(LAMP, "on").await?;
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! A bridge that goes away, comes back, or does not behave like one.

use super::bridge::KEY;
use super::house::{House, bridge_itself, connect, house, lamp, quick, until};
use super::support::{Log, Scratch, TestResult, within};
use crate::home::devices::Pace;
use crate::home::{HueStatus, Language, PairedBridge, StoredError};
use cave_home_hub::{Event, Home, HomeConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

#[tokio::test]
async fn a_bridge_comes_back_with_other_states() -> TestResult {
    let mut house = House::start(house(3, &["Kitchen"])).await?;
    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    house.is("light.kitchen", "unavailable").await?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::Away
        })
        .await?;
    house.light("turn_on", json!({"entity_id": "all"})).await?;

    house.bridge.happens_unheard(
        "update",
        &json!([
            {"id": "l1", "type": "light", "on": {"on": true}},
            {"id": "d1", "type": "device", "metadata": {"name": "Stove"}},
        ]),
    )?;
    let gone = json!([{"id": "l2", "type": "light"}, {"id": "d2", "type": "device"}]);
    house.bridge.happens_unheard("delete", &gone)?;
    house
        .bridge
        .happens_unheard("add", &json!(lamp(9, "New lamp")))?;
    house.bridge.comes_back().await?;
    house.is("light.lamp_1", "on").await?;
    house.is("light.lamp_3", "off").await?;
    house.is("light.new_lamp", "off").await?;
    assert_eq!(house.state("light.lamp_1")?.name(), "Stove");
    until("the lamp that is gone is removed", || {
        house.home.entities().get("light.lamp_2").is_none()
    })
    .await?;
    // And it hears again what happens.
    house.bridge.happens(
        "update",
        &json!([{"id": "l3", "type": "light", "on": {"on": true}}]),
    )?;
    house.is("light.lamp_3", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_home_that_starts_before_the_bridge_waits_for_it() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    within(house.devices.stop()).await?;
    assert!(house.home.states().is_state("light.lamp_1", "unavailable"));
    house.bridge.goes_away().await;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::Away
        })
        .await?;
    house.bridge.comes_back().await?;
    house.is("light.lamp_1", "off").await?;
    house.stop().await
}

#[tokio::test]
async fn an_answer_that_is_none_changes_nothing() -> TestResult {
    let mut house = House::start(house(2, &["Kitchen"])).await?;
    house
        .home
        .entities()
        .rename("light.lamp_1", Some("Stove"))?;
    let error = json!({"errors": [{"description": "not now"}], "data": []}).to_string();
    for answer in ["", "<html>", "{\"errors\": [], \"data\": []}", &error] {
        house.bridge.goes_away().await;
        house.is("light.lamp_1", "unavailable").await?;
        house
            .bridge
            .behave(|manners| manners.resources = Some(answer.to_owned()));
        let before = house.bridge.seen().len();
        house.bridge.comes_back().await?;
        // It asks again and again, and believes none of it.
        house
            .until("it has asked", || house.bridge.seen().len() > before + 5)
            .await?;
        assert!(house.home.states().is_state("light.lamp_1", "unavailable"));
        house.bridge.behave(|manners| manners.resources = None);
        house.is("light.lamp_1", "off").await?;
        assert_eq!(house.state("light.lamp_1")?.name(), "Stove");
    }
    house.stop().await
}

/// It says so little for a moment that its lamps seem to be gone.
#[tokio::test]
async fn a_bridge_that_has_only_just_started_loses_no_lamp() -> TestResult {
    let pace = Pace {
        look_again: Duration::from_secs(3),
        ..quick()
    };
    let mut house = House::start_at(house(2, &["Kitchen"]), pace).await?;
    house
        .home
        .entities()
        .rename("light.lamp_1", Some("Stove"))?;
    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    let itself = json!({"errors": [], "data": [bridge_itself()]}).to_string();
    house
        .bridge
        .behave(|manners| manners.resources = Some(itself));
    house.bridge.comes_back().await?;
    house
        .until("the bridge is back", || {
            house.devices.status() == HueStatus::Connected
        })
        .await?;
    assert!(house.home.states().is_state("light.lamp_1", "unavailable"));
    house.bridge.behave(|manners| manners.resources = None);
    house.is("light.lamp_1", "off").await?;
    assert_eq!(house.state("light.lamp_1")?.name(), "Stove");
    house.stop().await
}

#[tokio::test]
async fn an_event_that_is_none_does_not_end_the_others() -> TestResult {
    let house = House::start(house(2, &["Kitchen"])).await?;
    for text in [
        "data: nothing of the kind\n\n",
        "data: [{\"type\": \"rearranged\", \"id\": \"e\", \"data\": []}]\n\n",
        "data: [{\"type\": \"update\", \"id\": \"e\", \"data\": [3, {\"id\": \"l1\"}]}]\n\n",
        "nonsense\r\n\u{0}\n\n: hi\n\n",
    ] {
        house.bridge.says(text);
    }
    house.bridge.happens(
        "update",
        &json!([{"id": "l1", "type": "light", "on": {"on": true}}]),
    )?;
    house.is("light.lamp_1", "on").await?;

    // Something it does not know: it looks for itself.
    house
        .bridge
        .happens_unheard("add", &json!(lamp(9, "New lamp")))?;
    house.bridge.happens(
        "update",
        &json!([{"id": "l9", "type": "light", "on": {"on": true}}]),
    )?;
    house.is("light.new_lamp", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_slow_bridge_is_waited_for() -> TestResult {
    let mut house = House::start(house(2, &["Kitchen"])).await?;
    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    house
        .bridge
        .behave(|manners| manners.delay = Duration::from_secs(1));
    house.bridge.comes_back().await?;
    // What happens while it is still thinking is not lost either.
    let looks = |house: &House| {
        let seen = house.bridge.seen();
        seen.iter()
            .filter(|request| request.path == "/clip/v2/resource")
            .count()
    };
    let before = looks(&house);
    house
        .until("it is asked", || looks(&house) > before)
        .await?;
    house.bridge.happens(
        "update",
        &json!([{"id": "l1", "type": "light", "on": {"on": true}}]),
    )?;
    house.is("light.lamp_1", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_stream_that_has_gone_deaf_is_noticed() -> TestResult {
    let pace = Pace {
        quiet: Duration::from_millis(300),
        ..quick()
    };
    let house = House::start_at(house(1, &["Kitchen"]), pace).await?;
    house.bridge.happens_unheard(
        "update",
        &json!([{"id": "l1", "type": "light", "on": {"on": true}}]),
    )?;
    house.is("light.lamp_1", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_bridge_that_has_forgotten_the_home_has_to_be_paired_again() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    house.bridge.behave(|manners| manners.forgotten = true);
    house.bridge.comes_back().await?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::PairAgain
        })
        .await?;
    house.is("light.lamp_1", "unavailable").await?;

    house.bridge.behave(|manners| manners.forgotten = false);
    house.is("light.lamp_1", "off").await?;
    house.bridge.is_replaced().await?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::OtherBridge
        })
        .await?;
    house.is("light.lamp_1", "unavailable").await?;

    // The person presses the button of the new one.
    within(house.devices.stop()).await?;
    house.bridge.behave(|manners| manners.pressed = true);
    within(PairedBridge::pair(
        house.folder.path(),
        &house.bridge.host(),
    ))
    .await??;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house.is("light.lamp_1", "off").await?;
    house.stop().await
}

#[tokio::test]
async fn the_log_says_what_happens_and_not_the_key() -> TestResult {
    let log = Log::listen()?;
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    house
        .light("turn_on", json!({"entity_id": "light.lamp_1"}))
        .await?;
    house.bridge.behave(|manners| manners.forgotten = true);
    house.bridge.comes_back().await?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::PairAgain
        })
        .await?;
    house.bridge.goes_away().await;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::Away
        })
        .await?;
    house.bridge.behave(|manners| manners.forgotten = false);
    house.bridge.is_replaced().await?;
    house
        .until("the home knows", || {
            house.devices.status() == HueStatus::OtherBridge
        })
        .await?;
    house.stop().await?;
    let text = log.text();
    for status in ["PairAgain", "Away", "OtherBridge"] {
        assert!(
            text.contains(&format!("not there ({status})")),
            "{status}: {text}"
        );
    }
    assert!(!text.contains(KEY));
    Ok(())
}

#[tokio::test]
async fn it_ends_when_it_is_stopped_and_when_the_home_is() -> TestResult {
    let house_1 = House::start(house(1, &["Kitchen"])).await?;
    let before = house_1.bridge.seen().len();
    within(house_1.devices.stop()).await?;
    assert!(
        house_1
            .home
            .states()
            .is_state("light.lamp_1", "unavailable")
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(house_1.bridge.seen().len(), before);
    within(house_1.home.stop()).await??;

    let house_2 = House::start(house(1, &["Kitchen"])).await?;
    within(house_2.home.stop()).await??;
    house_2.bridge.happens(
        "update",
        &json!([{"id": "l1", "type": "light", "on": {"on": true}}]),
    )?;
    house_2
        .until("it has ended", || {
            house_2.devices.status() == HueStatus::Stopped
        })
        .await?;
    within(house_2.devices.stop()).await?;
    Ok(())
}

/// The lamp has no power before the hub starts again and afterwards. Whoever
/// listens hears of nothing, and so does a rule that warns of it.
#[tokio::test]
async fn a_lamp_without_power_has_not_changed_when_the_hub_starts_again() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    let radio = json!([
        {"id": "d1-radio", "type": "zigbee_connectivity", "status": "connectivity_issue"},
    ]);
    house.bridge.happens("update", &radio)?;
    house.is("light.lamp_1", "unavailable").await?;
    within(house.devices.stop()).await?;
    within(house.home.stop()).await??;

    let data_dir = house.folder.path().to_owned();
    house.home = Home::start(HomeConfig { data_dir })?;
    let (sender, heard) = channel();
    let listener = move |event: &Event| {
        if event.data["entity_id"] == "light.lamp_1" {
            let _ = sender.send(event.data["new_state"]["state"].clone());
        }
    };
    let bus = house.home.bus();
    let _listening = bus.async_listen_dyn("state_changed", Arc::new(listener));
    house.devices = connect(&house.folder, &house.home, quick())?;
    house
        .until("the bridge is connected", || {
            house.devices.status() == HueStatus::Connected
        })
        .await?;
    house.is("light.kitchen", "off").await?;
    let heard: Vec<Value> = heard.try_iter().collect();
    assert!(
        heard.iter().all(|state| state == "unavailable"),
        "{heard:?}"
    );
    house.stop().await
}

#[tokio::test]
async fn without_a_bridge_there_is_nothing_to_start() -> TestResult {
    let folder = Scratch::new()?;
    let data_dir = folder.path().to_owned();
    let home = Home::start(HomeConfig { data_dir })?;
    let error = connect(&folder, &home, quick())
        .err()
        .ok_or("it has started")?;
    assert!(
        matches!(error.downcast_ref(), Some(StoredError::NotPaired)),
        "{error}"
    );
    within(home.stop()).await??;
    Ok(())
}

#[test]
fn a_person_reads_how_the_bridge_is() {
    for language in Language::ALL {
        for status in [
            HueStatus::Away,
            HueStatus::PairAgain,
            HueStatus::OtherBridge,
        ] {
            let text = status.message(language).unwrap_or_default();
            assert!(text.matches('.').count() >= 2, "{status:?}: {text}");
        }
        for status in [
            HueStatus::Connecting,
            HueStatus::Connected,
            HueStatus::Stopped,
        ] {
            assert_eq!(status.message(language), None);
        }
    }
}

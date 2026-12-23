// SPDX-License-Identifier: Apache-2.0
//! The end, in every order.

use crate::strip::{Strip, kitchen, television};
use crate::support::{Hub, Scratch, TestResult, call, quick, within};
use cave_home_hub::{Home, HomeConfig};
use cave_home_lighting_wled::home::{Address, Wled, WledConfig};
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn strips_are_not_available_once_the_adapter_has_stopped() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let mut hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    assert!(hub.home.services().has_service("wled", "effect"));
    hub.stop_adapter().await?;
    assert_eq!(hub.shown().len(), 12);
    assert!(hub.shown().iter().all(|(_, state)| state == "unavailable"));
    assert!(!hub.home.services().has_service("wled", "effect"));
    // It can start again.
    hub.look_after(&[&strip], quick(), cave_home_lighting_wled::Lang::En)?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_command_ends_with_the_adapter() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let mut hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    strip.answers_commands(false);
    let data = json!({ "entity_id": "light.television" });
    let command = tokio::spawn(call(hub.home.clone(), "light.turn_off".to_owned(), data));
    strip.is_asked("POST /json/state", 1).await?;
    hub.stop_adapter().await?;
    let why = command.await?.err().ok_or("it has worked")?.to_string();
    assert!(why.contains("does not listen to it any more"), "{why}");
    hub.stop().await
}

#[tokio::test]
async fn an_adapter_that_is_dropped_ends_as_well() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let mut hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    drop(hub.adapter.take());
    hub.until_it_is("light.television", "unavailable").await?;
    assert!(!hub.home.services().has_service("wled", "effect"));
    hub.stop().await
}

/// The service belongs to the one that has started last.
#[tokio::test]
async fn an_adapter_that_ends_takes_no_service_of_another_one() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let mut hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    let before = hub.adapter.take().ok_or("no adapter")?;
    hub.look_after(&[], quick(), cave_home_lighting_wled::Lang::En)?;
    before.stop().await;
    assert!(hub.home.services().has_service("wled", "effect"));
    hub.stop_adapter().await?;
    assert!(!hub.home.services().has_service("wled", "effect"));
    hub.stop().await
}

#[tokio::test]
async fn the_home_can_stop_first() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let mut hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    within("the stop of the home", hub.home.stop()).await??;
    strip.app(|model| model.state["on"] = json!(false));
    hub.stop_adapter().await
}

/// Nothing of the adapter holds the home when both are gone.
#[tokio::test]
async fn nothing_is_left_of_a_home_that_has_ended() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let mut hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.television", "on").await?;
    let bus = Arc::downgrade(hub.home.bus());
    hub.stop_adapter().await?;
    hub.stop().await?;
    assert!(bus.upgrade().is_none());
    Ok(())
}

#[tokio::test]
async fn an_adapter_does_not_start_in_a_home_that_has_stopped() -> TestResult {
    let hub = Hub::empty()?;
    within("the stop of the home", hub.home.stop()).await??;
    let error = Wled::start(WledConfig::default(), &hub.home).err();
    let error = error.ok_or("it has started")?;
    assert_eq!(error.to_string(), "the home has stopped");
    Ok(())
}

#[test]
fn an_adapter_needs_something_to_run_on() -> TestResult {
    let scratch = Scratch::new()?;
    let home = Home::start(HomeConfig {
        data_dir: scratch.path().to_owned(),
    })?;
    assert!(Wled::start(WledConfig::default(), &home).is_err());
    Ok(())
}

#[test]
fn an_address_is_what_a_person_writes() -> TestResult {
    for (text, host, port) in [
        ("192.0.2.10", "192.0.2.10", 80),
        ("http://192.0.2.10/", "192.0.2.10", 80),
        ("Strip.example.net:8080", "strip.example.net", 8080),
        ("192.0.2.10:80", "192.0.2.10", 80),
        ("[2001:db8::7]", "2001:db8::7", 80),
        ("[2001:db8::7]:81", "2001:db8::7", 81),
    ] {
        let address: Address = format!(" {text}\n").parse()?;
        assert_eq!((address.host(), address.port()), (host, port), "{text}");
        assert_eq!(address.to_string(), text);
    }
    // Two ways to write one place.
    let written = ["192.0.2.10", "http://192.0.2.10:80/"];
    let [one, other] = written.map(str::parse::<Address>);
    assert_eq!(one?, other?);
    for text in [
        "",
        "http://",
        "https://192.0.2.10",
        "192.0.2.10/json",
        "me@192.0.2.10",
        "192.0.2.10:0",
        "192.0.2.10:99999",
        "192.0.2.10:x",
        "192.0.2.10:",
        "a b",
        "strip?x",
        "strip\r\nX: y",
    ] {
        let error = text.parse::<Address>().err().ok_or(text)?;
        assert!(
            error.to_string().contains("write it like 192.0.2.10"),
            "{text}"
        );
    }
    Ok(())
}

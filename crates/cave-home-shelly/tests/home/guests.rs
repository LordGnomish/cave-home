// SPDX-License-Identifier: Apache-2.0
//! Those that find the hub by themselves: who gets in by a call, and what is
//! left of a sensor that does not call any more.

use crate::modern::{Fault, Model, Modern};
use crate::relays::boiler;
use crate::sleepers::bath;
use crate::support::{Hub, TestError, TestResult, impatient, settings};
use cave_home_shelly::{Pace, Password, ShellyConfig, ShellyDevice, Trouble};
use futures::future::try_join_all;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

/// The sensor in the bath, which calls each second. Its time is over after two.
fn quick_bath() -> Model {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    model
}

/// Something with the name of the relay, whose switch is on.
fn caller() -> Model {
    let mut model = boiler();
    model.status["switch:0"]["output"] = json!(true);
    model
}

async fn a_while() -> TestResult {
    tokio::time::sleep(Duration::from_secs(2)).await;
    Ok(())
}

#[tokio::test]
async fn only_what_sleeps_is_let_in_by_its_call() -> TestResult {
    let relay = Modern::plug_in(boiler()).await?;
    let config = "Shelly.GetConfig".to_owned();
    relay.with(|model| model.answers.insert(config, Fault::Never));
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![relay.told()?])?
    })?;
    // The first talk with the relay breaks off, and something calls by its
    // name at this moment.
    relay.is_asked("Shelly.GetConfig", 1).await?;
    let caller = Modern::plug_in(caller()).await?;
    assert!(caller.wakes_up(hub.visitors()?, a_while()).await.is_err());
    assert_eq!(hub.state("switch.boiler"), None);
    relay.with(|model| model.answers.clear());
    hub.until_it_is("switch.boiler", "off").await?;
    hub.call("switch.turn_on", "switch.boiler", json!({}))
        .await?;
    assert_eq!(relay.asked_for("Switch.Set").len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn only_what_sleeps_is_let_in_while_a_password_is_wrong() -> TestResult {
    let relay = Modern::plug_in(boiler().locked("open sesame")).await?;
    let slow = Fault::Slow(Duration::from_millis(150));
    let config = "Shelly.GetConfig".to_owned();
    relay.with(|model| model.answers.insert(config, slow));
    let wrong = ShellyDevice {
        password: Some(Password::new("open barley")),
        ..relay.told()?
    };
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            wrong_password: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![wrong])?
    })?;
    relay.is_asked("Shelly.GetDeviceInfo", 1).await?;
    let caller = Modern::plug_in(caller()).await?;
    assert!(caller.wakes_up(hub.visitors()?, a_while()).await.is_err());
    assert_eq!(hub.state("switch.boiler"), None);
    assert_eq!(hub.trouble(), Some(Trouble::WrongPassword));
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_does_not_sleep_any_more_is_asked_at_its_address() -> TestResult {
    let mut sensor = Modern::plug_in(bath()).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![sensor.told()?])?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    sensor.unplug().await;
    // Something with its name calls, and says that it is always awake.
    let mut model = bath();
    model.config["sys"]["cfg_rev"] = json!(12);
    model.status["sys"]["cfg_rev"] = json!(12);
    model.status["sys"]["wakeup_period"] = json!(0);
    model.status["humidity:0"]["rh"] = json!(99.0);
    let other = Modern::plug_in(model).await?;
    assert!(other.wakes_up(hub.visitors()?, a_while()).await.is_err());
    assert_eq!(hub.state("sensor.bath_humidity").as_deref(), Some("55.0"));
    hub.stop().await
}

#[tokio::test]
async fn what_was_not_asked_for_is_not_forgotten() -> TestResult {
    let new = || Model::new("shelly1minig3", "S3SW-001X8EU", "00005E005364").called("Garden");
    let mut model = new();
    model.components = vec![json!({
        "key": "boolean:200", "status": {"value": false},
        "config": {"name": "Automatic", "meta": {"ui": {"view": "toggle"}}},
    })];
    let mut garden = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![garden.told()?])?
    })?;
    let id = "switch.garden_automatic";
    hub.until_it_is(id, "off").await?;
    hub.home.entities().rename(id, Some("Watering"))?;
    garden.unplug().await;
    hub.until_it_is(id, "unavailable").await?;
    // The same device runs on a battery for a while. It calls then, and is not
    // asked what its household has made.
    let mut model = new().having("humidity:0", json!({"name": null}), json!({"rh": 55.0}));
    model.status["sys"]["wakeup_period"] = json!(7200);
    let asleep = Modern::plug_in(model).await?;
    let is_there = async { hub.until_it_is("sensor.garden_humidity", "55.0").await };
    asleep.wakes_up(hub.visitors()?, is_there).await?;
    garden.plug_in_again().await?;
    hub.until_it_is(id, "off").await?;
    let state = hub.home.states().get(id).ok_or("no switch")?;
    assert_eq!(state.name(), "Watering");
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_calls_has_its_name_in_the_list() -> TestResult {
    let mut bath = Modern::plug_in(bath()).await?;
    let told = [
        ShellyDevice {
            mac: Some("00005E005371".to_owned()),
            ..bath.told()?
        },
        bath.told()?,
    ];
    bath.unplug().await;
    // Its address is enough if it was found there once.
    for (told, is_found) in told.into_iter().zip([false, true]) {
        let hub = Hub::set_up(ShellyConfig {
            pace: impatient(),
            ..settings(vec![told])?
        })?;
        hub.until_there_is_trouble().await?;
        let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
        bath.wakes_up(hub.visitors()?, is_there).await?;
        if is_found {
            bath.plug_in_again().await?;
        }
        hub.until_there_is_no_trouble().await?;
        bath.unplug().await;
        let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
        let listed = adapter.devices().pop().ok_or("no device")?;
        assert_eq!(listed.name.as_deref(), Some("Bath"));
        assert_eq!(listed.mac.as_deref(), Some("00005E005371"));
        hub.stop().await?;
    }
    Ok(())
}

/// A home with a file for the last words, and nobody in the settings.
fn at_home() -> Result<(Hub, PathBuf), TestError> {
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    hub.look_after(with_file(&memory)?)?;
    Ok((hub, memory))
}

fn with_file(memory: &std::path::Path) -> Result<ShellyConfig, TestError> {
    Ok(ShellyConfig {
        memory: Some(memory.to_owned()),
        ..settings(Vec::new())?
    })
}

/// Have `sensor` call the hub, and wait until it is in the home.
async fn calls(hub: &Hub, sensor: &Modern) -> TestResult {
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    sensor.wakes_up(hub.visitors()?, is_there).await
}

/// The names of all entities the home knows.
fn known(hub: &Hub) -> Vec<String> {
    let entities = hub.home.entities().list().into_iter();
    entities.map(|entity| entity.entity_id).collect()
}

async fn until_all_are_gone(hub: &Hub) -> TestResult {
    hub.until("nothing is left", |hub| known(hub).is_empty())
        .await
}

#[tokio::test]
async fn a_sensor_that_does_not_call_any_more_leaves_nothing_behind() -> TestResult {
    let bath = Modern::plug_in(quick_bath()).await?;
    let (hub, _) = at_home()?;
    calls(&hub, &bath).await?;
    until_all_are_gone(&hub).await?;
    assert_eq!(hub.home.devices().list().len(), 0);
    // It has a new battery and another name: the rules find it as before.
    bath.with(|model| {
        model.config["sys"]["device"]["name"] = json!("Laundry");
        model.status["sys"]["wakeup_period"] = json!(7200);
    });
    calls(&hub, &bath).await?;
    let state = hub.home.states().get("sensor.bath_humidity");
    let state = state.ok_or("no sensor")?;
    assert_eq!(state.name(), "Laundry Humidity");
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_whose_time_is_over_at_the_start_leaves_nothing_behind() -> TestResult {
    let bath = Modern::plug_in(bath()).await?;
    let (hub, memory) = at_home()?;
    calls(&hub, &bath).await?;
    let count = known(&hub).len();
    let mut hub = hub.restart().await?;
    // An ordinary stop takes nothing away.
    assert_eq!(known(&hub).len(), count);
    let mut kept: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&memory)?)?;
    let device = &mut kept["devices"]["00005E005371"];
    let heard = device["heard"].as_u64().ok_or("no time")?;
    device["heard"] = json!(heard - 24 * 3600);
    std::fs::write(&memory, kept.to_string())?;
    hub.look_after(with_file(&memory)?)?;
    until_all_are_gone(&hub).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_somebody_has_named_or_put_in_a_room_stays() -> TestResult {
    let id = "sensor.bath_humidity";
    for given in ["name", "room", "name of the device", "room of the device"] {
        let bath = Modern::plug_in(quick_bath()).await?;
        let (hub, _) = at_home()?;
        calls(&hub, &bath).await?;
        let count = known(&hub).len();
        let entity = hub.home.entities().get(id).ok_or("no sensor")?;
        let device = entity.device_id.ok_or("no device")?;
        let room = hub.home.areas().create("Bath")?;
        match given {
            "name" => drop(hub.home.entities().rename(id, Some("Damp"))?),
            "room" => drop(hub.home.entities().set_area(id, Some(&room.id))?),
            "name of the device" => drop(hub.home.devices().rename(&device, Some("Damp"))?),
            _ => drop(hub.home.devices().set_area(&device, Some(&room.id))?),
        }
        hub.until_it_is(id, "unavailable").await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        // All of it, and not only what has a name.
        assert_eq!(known(&hub).len(), count, "{given}");
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn what_is_remembered_of_guests_leaves_room_for_the_others() -> TestResult {
    let pump = (json!({"name": "Pump"}), json!({"output": false}));
    let model = boiler().having("switch:1", pump.0.clone(), pump.1.clone());
    let relay = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![relay.told()?])?;
    let id = "switch.pump";
    hub.until_it_is(id, "off").await?;
    hub.home.entities().rename(id, Some("Watering"))?;
    // The pump is away for a while.
    relay.is_set_up(|model| {
        for all in [&mut model.config, &mut model.status] {
            all.as_object_mut().map(|all| all.remove("switch:1"));
        }
    });
    hub.until("the pump is gone", |hub| hub.state(id).is_none())
        .await?;
    // Meanwhile sensors with many values call, each of them once.
    let mut guests = Vec::new();
    for number in 0..12 {
        let mac = format!("00005E0055{number:02}");
        let mut model = Model::new("shellyhtg3", "S3SN-0U12A", &mac).called("Guest");
        for id in 0..100 {
            model = model.having(&format!("humidity:{id}"), json!({}), json!({"rh": 1.0}));
        }
        model.status["sys"]["wakeup_period"] = json!(1);
        guests.push(Modern::plug_in(model).await?);
    }
    let door = hub.visitors()?;
    let are_there = guests.iter().map(|guest| {
        let are_there = hub.until("all are there", |hub| known(hub).len() > 1200);
        guest.wakes_up(door, are_there)
    });
    try_join_all(are_there).await?;
    hub.until("all are gone", |hub| known(hub).len() < 100)
        .await?;
    relay.is_set_up(|model| {
        (model.config["switch:1"], model.status["switch:1"]) = pump;
    });
    hub.until_it_is(id, "off").await?;
    let state = hub.home.states().get(id).ok_or("no pump")?;
    assert_eq!(state.name(), "Watering");
    hub.stop().await
}

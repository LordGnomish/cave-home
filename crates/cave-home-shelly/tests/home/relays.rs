// SPDX-License-Identifier: Apache-2.0
//! Relays behind switches, and plugs: what the home shows of them, how it
//! follows the wall, and how they are switched.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Changes, Hub, TestError, TestResult, call, quick, settings};
use cave_home_shelly::{Language, Pace, ShellyConfig};
use serde_json::json;
use std::time::Duration;

/// A relay that measures what it switches.
pub fn boiler() -> Model {
    Model::new("shellyplus1pm", "SNSW-001P16EU", "00005E005301")
        .called("Boiler")
        .having(
            "switch:0",
            json!({"name": null, "in_mode": "follow"}),
            json!({
                "source": "init", "output": false, "apower": 0.0, "voltage": 231.4,
                "current": 0.0, "aenergy": {"total": 1234.567, "minute_ts": 1_700_000_040},
                "temperature": {"tC": 41.2, "tF": 106.2},
            }),
        )
        .having(
            "input:0",
            json!({"name": null, "type": "switch", "enable": true}),
            json!({"state": false}),
        )
}

/// Two relays in one box: one switches a lamp, the other a fan.
fn hall() -> Model {
    let mut model = Model::new("shellyplus2pm", "SNSW-102P16EU", "00005E005302")
        .called("Hall")
        .having(
            "switch:0",
            json!({"name": "Ceiling"}),
            json!({"output": true, "apower": 8.1}),
        )
        .having(
            "switch:1",
            json!({"name": null}),
            json!({"output": false, "apower": 0.0}),
        );
    model.config["sys"]["ui_data"] = json!({"consumption_types": ["lights", "fan"]});
    model
}

#[tokio::test]
async fn a_relay_is_in_the_home_with_what_it_measures() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    let shown = hub.shown();
    let expected = [
        ("binary_sensor.boiler_input_0", "off"),
        ("binary_sensor.boiler_overcurrent", "off"),
        ("binary_sensor.boiler_overheating", "off"),
        ("binary_sensor.boiler_overload", "off"),
        ("binary_sensor.boiler_overvoltage", "off"),
        ("sensor.boiler_current", "0.0"),
        ("sensor.boiler_energy", "1.234567"),
        ("sensor.boiler_power", "0.0"),
        ("sensor.boiler_voltage", "231.4"),
        ("switch.boiler", "off"),
        ("update.boiler_update", "off"),
    ];
    let expected = expected.map(|(id, state)| (id.to_owned(), state.to_owned()));
    assert_eq!(shown, expected);
    assert_eq!(
        hub.attributes("sensor.boiler_energy"),
        json!({
            "device_class": "energy", "unit_of_measurement": "kWh",
            "state_class": "total_increasing", "friendly_name": "Boiler Energy",
        })
    );
    let entity = hub
        .home
        .entities()
        .get("switch.boiler")
        .ok_or("no switch")?;
    assert_eq!(
        (entity.platform.as_str(), entity.unique_id.as_str()),
        ("shelly", "00005E005301-switch:0")
    );
    let energy = hub.home.entities().get("sensor.boiler_energy");
    let energy = energy.ok_or("no sensor")?;
    assert_eq!(energy.unique_id, "00005E005301-switch:0-energy");
    assert_eq!(
        hub.device("switch.boiler")?,
        json!({
            "config_entries": ["shelly"], "identifiers": [["shelly", "00005E005301"]],
            "connections": [["mac", "00:00:5e:00:53:01"]], "manufacturer": "Shelly", "model": "Shelly Plus 1PM",
            "name": "Boiler", "hw_version": "gen2", "sw_version": "1.4.4",
        })
    );
    assert_eq!(hub.home.devices().list().len(), 1);
    let adapter = format!("{:?}", hub.adapter);
    assert!(adapter.contains("name: Some(\"Boiler\")"), "{adapter}");
    hub.stop().await
}

#[tokio::test]
async fn the_home_follows_the_switch_on_the_wall() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    let mut changes = Changes::of(&hub.home);
    let looks = boiler.asked_for("Shelly.GetStatus").len();
    boiler.changes("input:0", json!({"state": true}));
    boiler.changes("switch:0", json!({"output": true, "source": "switch"}));
    hub.until_it_is("switch.boiler", "on").await?;
    boiler.changes("switch:0", json!({"apower": 1999.5}));
    hub.until_it_is("sensor.boiler_power", "1999.5").await?;
    assert_eq!(
        hub.state("binary_sensor.boiler_input_0").as_deref(),
        Some("on")
    );
    // What was not named stays, and nobody had to ask.
    assert_eq!(hub.state("sensor.boiler_voltage").as_deref(), Some("231.4"));
    assert_eq!(boiler.asked_for("Shelly.GetStatus").len(), looks);
    assert_eq!(changes.so_far("switch.boiler").len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn a_command_is_done_when_the_device_says_so() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.call("switch.turn_on", "switch.boiler", json!({}))
        .await?;
    hub.until_it_is("switch.boiler", "on").await?;
    assert_eq!(
        boiler.asked_for("Switch.Set"),
        [json!({"id": 0, "on": true})]
    );

    // It takes the command and does nothing: the home does not believe it.
    let nothing = r#"{"id": 0}"#.to_owned();
    boiler.with(|model| {
        model
            .answers
            .insert("Switch.Set".to_owned(), Fault::Error(-109, "Not now"))
    });
    let mut changes = Changes::of(&hub.home);
    let why = hub
        .refused("switch.turn_off", "switch.boiler", json!({}))
        .await?;
    assert_eq!(
        why,
        "switch.boiler: the device cannot be reached: it did not take the command — try it again"
    );
    assert!(changes.so_far("switch.boiler").is_empty(), "{nothing}");
    assert_eq!(hub.state("switch.boiler").as_deref(), Some("on"));
    hub.stop().await
}

#[tokio::test]
async fn a_box_with_two_relays_is_a_device_with_two_parts() -> TestResult {
    let hall = Modern::plug_in(hall()).await?;
    let hub = Hub::with(vec![hall.told()?])?;
    // The household has said that the first one is a lamp, and has named it.
    hub.until_it_is("light.ceiling", "on").await?;
    hub.until_it_is("switch.hall_output_1", "off").await?;
    assert_eq!(hub.state("switch.ceiling"), None);
    assert_eq!(
        hub.attribute("light.ceiling", "supported_color_modes"),
        json!(["onoff"])
    );
    assert_eq!(hub.attribute("light.ceiling", "color_mode"), json!("onoff"));
    assert_eq!(hub.state("sensor.ceiling_power").as_deref(), Some("8.1"));
    assert_eq!(
        hub.device("light.ceiling")?,
        json!({
            "config_entries": ["shelly"], "identifiers": [["shelly", "00005E005302-switch:0"]],
            "connections": [], "manufacturer": "Shelly", "model": "Shelly Plus 2PM",
            "name": "Ceiling", "part_of": "Hall",
        })
    );
    assert_eq!(hub.device("update.hall_update")?["name"], json!("Hall"));
    assert_eq!(hub.home.devices().list().len(), 3);

    hub.call("light.turn_off", "light.ceiling", json!({}))
        .await?;
    hub.until_it_is("light.ceiling", "off").await?;
    assert_eq!(
        hall.asked_for("Switch.Set"),
        [json!({"id": 0, "on": false})]
    );
    hub.stop().await
}

#[tokio::test]
async fn a_relay_that_becomes_a_lamp_is_one() -> TestResult {
    let button = json!({"name": "Door bell", "type": "button"});
    let hall = hall().having("input:5", button, json!({"state": null}));
    let hall = Modern::plug_in(hall).await?;
    let hub = Hub::with(vec![hall.told()?])?;
    hub.until_it_is("switch.hall_output_1", "off").await?;
    hall.press(5, "single_push");
    let bell = "event.hall_door_bell";
    hub.until_it_has(bell, "event_type", json!("single_push"))
        .await?;
    let pressed = hub.state(bell);
    hall.is_set_up(|model| {
        model.config["sys"]["ui_data"]["consumption_types"] = json!(["lights", "Lighting"]);
        model.config["switch:1"]["name"] = json!("Mirror");
    });
    hub.until_it_is("light.mirror", "off").await?;
    // The switch is gone, and not only hidden.
    hub.until("the switch is gone", |hub| {
        hub.home.entities().get("switch.hall_output_1").is_none()
    })
    .await?;
    // What has happened before is still known, also after the next change.
    hall.changes("switch:0", json!({"output": false}));
    hub.until_it_is("light.ceiling", "off").await?;
    assert_eq!(hub.state(bell), pressed);
    hub.stop().await
}

#[tokio::test]
async fn two_people_at_once_both_hear_what_became_of_it() -> TestResult {
    let hall = Modern::plug_in(hall()).await?;
    let hub = Hub::with(vec![hall.told()?])?;
    hub.until_it_is("switch.hall_output_1", "off").await?;
    let ask = |service: &str, id: &str| {
        call(
            hub.home.clone(),
            service.to_owned(),
            json!({"entity_id": id}),
        )
    };
    let (one, other, third) = tokio::join!(
        ask("light.turn_off", "light.ceiling"),
        ask("switch.turn_on", "switch.hall_output_1"),
        ask("light.turn_off", "light.ceiling"),
    );
    one?;
    other?;
    third?;
    hub.until_it_is("light.ceiling", "off").await?;
    hub.until_it_is("switch.hall_output_1", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_button_on_the_wall_is_an_event() -> TestResult {
    let model = Model::new("shellyplusi4", "SNSN-0024X", "00005E005304")
        .called("Hall buttons")
        .having(
            "input:0",
            json!({"name": "Door bell", "type": "button", "enable": true}),
            json!({"state": null}),
        )
        .having(
            "input:1",
            json!({"name": null, "type": "button", "enable": true}),
            json!({"state": null}),
        )
        .having(
            "input:2",
            json!({"name": null, "type": "button", "enable": false}),
            json!({"state": null}),
        );
    let buttons = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![buttons.told()?])?;
    hub.until_it_is("event.hall_buttons_door_bell", "unknown")
        .await?;
    let shown = hub.attributes("event.hall_buttons_door_bell");
    assert_eq!(shown["device_class"], json!("button"));
    assert_eq!(shown["event_type"], json!(null));
    assert_eq!(
        shown["event_types"],
        json!([
            "btn_down",
            "btn_up",
            "single_push",
            "double_push",
            "triple_push",
            "long_push"
        ])
    );
    assert_eq!(hub.state("event.hall_buttons_input_2"), None);
    let mut clicks = Changes::told_by(&hub.home, "shelly.click");
    buttons.press(1, "double_push");
    hub.until_it_has(
        "event.hall_buttons_input_1",
        "event_type",
        json!("double_push"),
    )
    .await?;
    let first = hub.state("event.hall_buttons_input_1");
    assert!(
        first.as_deref().is_some_and(|time| time.starts_with("20")),
        "{first:?}"
    );
    // The same once more is another press.
    tokio::time::sleep(Duration::from_millis(5)).await;
    buttons.press(1, "double_push");
    hub.until("another press", |hub| {
        hub.state("event.hall_buttons_input_1") != first
    })
    .await?;
    assert_eq!(
        hub.state("event.hall_buttons_door_bell").as_deref(),
        Some("unknown")
    );
    let data = clicks.data().ok_or("no click")?;
    assert_eq!(
        (&data["channel"], &data["click_type"], &data["generation"]),
        (&json!(2), &json!("double_push"), &json!(2))
    );
    assert!(data["device_id"].is_string());
    hub.stop().await
}

#[tokio::test]
async fn names_are_in_the_language_of_the_home() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::speaking(vec![boiler.told()?], Language::German)?;
    hub.until_it_is("sensor.boiler_leistung", "0.0").await?;
    hub.until_it_is("binary_sensor.boiler_eingang_0", "off")
        .await?;
    hub.stop().await?;
    let hub = Hub::speaking(vec![boiler.told()?], Language::Turkish)?;
    hub.until("the power has a name", |hub| {
        hub.home
            .states()
            .get("sensor.boiler_guc")
            .is_some_and(|state| state.name() == "Boiler Güç")
    })
    .await?;
    hub.stop().await
}

#[tokio::test]
async fn an_update_that_is_there_is_shown() -> TestResult {
    let mut model = boiler();
    model.status["sys"]["available_updates"] = json!({"stable": {"version": "1.5.0"}});
    let boiler = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("update.boiler_update", "on").await?;
    let shown = hub.attributes("update.boiler_update");
    assert_eq!(shown["installed_version"], json!("1.4.4"));
    assert_eq!(shown["latest_version"], json!("1.5.0"));
    hub.stop().await
}

#[tokio::test]
async fn a_name_and_a_room_that_a_person_gives_stay() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let mut hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    let bath = hub.home.areas().create("Bath")?;
    hub.home
        .entities()
        .rename("switch.boiler", Some("Hot water"))?;
    hub.home
        .entities()
        .set_area("switch.boiler", Some(&bath.id))?;
    let mut hub = {
        hub.stop_adapter().await?;
        hub.until_it_is("switch.boiler", "unavailable").await?;
        hub.look_after(crate::support::settings(vec![boiler.told()?])?)?;
        hub.until_it_is("switch.boiler", "off").await?;
        hub.restart().await?
    };
    assert_eq!(hub.state("switch.boiler").as_deref(), Some("unavailable"));
    hub.look_after(crate::support::settings(vec![boiler.told()?])?)?;
    hub.until_it_is("switch.boiler", "off").await?;
    let state = hub.home.states().get("switch.boiler").ok_or("no switch")?;
    assert_eq!(state.name(), "Hot water");
    let area = hub.home.entities().area_of("switch.boiler");
    assert_eq!(area.map(|area| area.name).as_deref(), Some("Bath"));
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_tells_is_asked_now_and_then() -> TestResult {
    let hall = Modern::plug_in(hall()).await?;
    let config = |look, settle| -> Result<ShellyConfig, TestError> {
        Ok(ShellyConfig {
            pace: Pace {
                look: Duration::from_millis(look),
                settle: Duration::from_millis(settle),
                ..quick()
            },
            ..settings(vec![hall.told()?])?
        })
    };
    let hub = Hub::set_up(config(600_000, 600_000)?)?;
    hub.until_it_is("light.ceiling", "on").await?;
    hall.is_set_up(|model| model.config["switch:1"]["name"] = json!("Mirror"));
    hall.changes("switch:0", json!({"output": false}));
    hub.until_it_is("light.ceiling", "off").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(hall.asked_for("Shelly.GetStatus").len(), 1);
    // There may be more of it: the settings are read a moment later.
    assert_eq!(hall.asked_for("Shelly.GetConfig").len(), 1);
    hub.stop().await?;

    // Something it has not told.
    let hub = Hub::set_up(config(50, 20)?)?;
    hub.until_it_is("light.ceiling", "off").await?;
    hall.with(|model| {
        model.status["switch:0"]["output"] = json!(true);
        model.config["sys"]["cfg_rev"] = json!(99);
        model.status["sys"]["cfg_rev"] = json!(99);
        model.config["switch:1"]["name"] = json!("Window");
    });
    hub.until_it_is("light.ceiling", "on").await?;
    hub.until("the relay has its new name", |hub| {
        let states = hub.home.states().all(None);
        states.iter().any(|state| state.name() == "Window")
    })
    .await?;
    hub.stop().await
}

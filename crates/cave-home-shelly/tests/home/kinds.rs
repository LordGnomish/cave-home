// SPDX-License-Identifier: Apache-2.0
//! Circuit breakers, fans and remote controls. What they are in the home is
//! compared with Home Assistant in `asked.rs`; here is how they behave.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult};
use serde_json::json;

#[tokio::test]
async fn a_breaker_that_has_tripped_says_so() -> TestResult {
    let model = Model::new("shellypro1cb", "SPCB-01VENEU", "00005E005331")
        .called("Workshop")
        .having(
            "cb:0",
            json!({"name": null}),
            json!({"output": true, "safety": false}),
        );
    let board = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![board.told()?])?;
    let id = "switch.workshop";
    hub.until_it_is(id, "on").await?;
    let of = |key: &str| json!({ "output": key == "on" });
    board.changes("cb:0", of("off"));
    hub.until_it_is(id, "off").await?;
    let tripped = Fault::Error(-110, "Remote control is disabled");
    board.with(|model| model.answers.insert("CB.Set".to_owned(), tripped));
    let why = hub.refused("switch.turn_on", id, json!({})).await?;
    assert_eq!(
        why,
        "switch.workshop: the device has not done it: it has tripped and can only be switched on \
         at the circuit breaker itself — find out why it has tripped before you do"
    );
    board.with(|model| model.answers.clear());
    board.changes("cb:0", of("on"));
    hub.until_it_is(id, "on").await?;
    // Somebody works at the board, and has locked it.
    board.changes("cb:0", json!({"safety": true, "output": false}));
    hub.until_it_is(id, "unavailable").await?;
    hub.until_it_is("binary_sensor.workshop_safety_switch", "off")
        .await?;
    board.is_set_up(|_| ());
    board.changes("cb:0", json!({"safety": false}));
    hub.until_it_is(id, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_fan_by_another_maker_is_one() -> TestResult {
    let mut model = Model::new("shellyxmod", "S3XT-0S", "00005E005332")
        .called("Shower")
        .having(
            "fan:0",
            json!({"name": null}),
            json!({
                "on": true, "speed": 40, "mode": "auto", "boost": {"active": false},
                "hum": {"level": "high"},
            }),
        );
    model.info["jwt"] = json!({"n": "Vent 100", "m": "Example Fans"});
    let shower = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![shower.told()?])?;
    let id = "fan.shower";
    hub.until_it_is(id, "on").await?;
    let device = hub.device(id)?;
    assert_eq!(device["manufacturer"], json!("Example Fans"));
    assert_eq!(device["model"], json!("Vent 100"));
    assert_eq!(hub.attribute(id, "percentage"), json!(40));
    assert_eq!(
        hub.state("sensor.shower_humidity_level").as_deref(),
        Some("high")
    );
    // Somebody wants less of it, and that is not what it measures any more.
    hub.call("fan.set_percentage", id, json!({"percentage": 20}))
        .await?;
    hub.until_it_has(id, "percentage", json!(20)).await?;
    hub.until_it_has(id, "preset_mode", json!("manual")).await?;
    // It is at its fastest for a while only when it runs by itself.
    hub.until_it_is("switch.shower_boost", "unavailable")
        .await?;
    hub.call(
        "fan.turn_on",
        id,
        json!({"preset_mode": "auto", "percentage": 90}),
    )
    .await?;
    hub.until_it_is("switch.shower_boost", "off").await?;
    shower.changes("fan:0", json!({"on": false}));
    hub.until_it_is(id, "off").await?;
    assert_eq!(hub.attribute(id, "percentage"), json!(0));
    hub.stop().await
}

#[tokio::test]
async fn a_remote_control_belongs_to_what_it_is_for() -> TestResult {
    let mut model =
        Model::new("shellyirg4", "S4CC-0D1XX1WW1", "00005E005333").called("Living room");
    model.config["irdevice:200"] = json!({"id": 200, "name": "Television"});
    let code = |id: u64, name: &str, own: &str| {
        json!({
            "key": format!("ircode:{id}"), "status": {"uid": own},
            "config": {"name": name, "device_id": 200},
        })
    };
    model.components = vec![code(200, "Louder", "a1"), code(201, "Quieter", "b2")];
    let remote = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![remote.told()?])?;
    let id = "button.television_louder";
    hub.until("the button is there", |hub| hub.state(id).is_some())
        .await?;
    let device = hub.device(id)?;
    assert_eq!(device["name"], json!("Television"));
    assert_eq!(device["part_of"], json!("Living room"));
    remote.with(|model| {
        let taken = Fault::Says(json!({}));
        model.answers.insert("IRCode.Emit".to_owned(), taken)
    });
    hub.call("button.press", id, json!({})).await?;
    assert_eq!(remote.asked_for("IRCode.Emit"), [json!({"id": 200})]);
    // It forgets a button and learns another one, which gets its number.
    remote.is_set_up(|model| model.components[0] = code(200, "Channel up", "c3"));
    hub.until("the new one is there", |hub| {
        hub.state("button.television_channel_up").is_some()
    })
    .await?;
    assert_eq!(hub.state(id), None);
    hub.stop().await
}

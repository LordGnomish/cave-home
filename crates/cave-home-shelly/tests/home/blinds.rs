// SPDX-License-Identifier: Apache-2.0
//! Blinds, with and without a position, and their slats.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult, call, settings};
use serde_json::{Value, json};
use std::time::Duration;

pub fn blind() -> Model {
    Model::new("shelly2pmg3", "S3SW-002P16EU", "00005E005331")
        .called("Bedroom")
        .having(
            "cover:0",
            json!({"name": null, "slat": {"enable": true}}),
            json!({
                "state": "stopped", "apower": 0.0, "pos_control": true, "current_pos": 30,
                "slat_pos": 50, "aenergy": {"total": 12.0},
            }),
        )
}

#[tokio::test]
async fn a_blind_has_a_position_and_slats() -> TestResult {
    let blind = Modern::plug_in(blind()).await?;
    let hub = Hub::with(vec![blind.told()?])?;
    hub.until_it_is("cover.bedroom", "open").await?;
    assert_eq!(
        hub.attributes("cover.bedroom"),
        json!({
            "device_class": "shutter", "supported_features": 255, "is_closed": false,
            "current_position": 30, "current_tilt_position": 50, "friendly_name": "Bedroom",
            "closed_tilt_positions": [0], "open_tilt_position": 100,
        })
    );
    assert_eq!(hub.state("sensor.bedroom_energy").as_deref(), Some("0.012"));
    // Somebody closes it at the wall. The device tells only when it begins and
    // when it ends, so it is asked in between.
    blind.changes("cover:0", json!({"state": "closing"}));
    hub.until_it_is("cover.bedroom", "closing").await?;
    blind.with(|model| model.status["cover:0"]["current_pos"] = json!(12));
    hub.until_it_has("cover.bedroom", "current_position", json!(12))
        .await?;
    blind.changes("cover:0", json!({"state": "closed", "current_pos": 0}));
    hub.until_it_is("cover.bedroom", "closed").await?;
    assert_eq!(hub.attribute("cover.bedroom", "is_closed"), json!(true));
    let asked = blind.asked_for("Cover.GetStatus").len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(blind.asked_for("Cover.GetStatus").len() <= asked + 1);
    hub.stop().await
}

#[tokio::test]
async fn a_blind_that_does_not_know_where_it_is_opens_and_closes() -> TestResult {
    let mut model = blind();
    model.config["cover:0"]["slat"] = json!({"enable": false});
    model.status["cover:0"] = json!({"id": 0, "state": "opening", "pos_control": false});
    let blind = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![blind.told()?])?;
    hub.until_it_is("cover.bedroom", "opening").await?;
    assert_eq!(
        hub.attribute("cover.bedroom", "supported_features"),
        json!(11)
    );
    assert_eq!(
        hub.attribute("cover.bedroom", "current_position"),
        json!(null)
    );
    blind.changes("cover:0", json!({"state": "open"}));
    hub.until_it_is("cover.bedroom", "open").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_blind_goes_where_somebody_wants_it() -> TestResult {
    let blind = Modern::plug_in(blind()).await?;
    let hub = Hub::with(vec![blind.told()?])?;
    let id = "cover.bedroom";
    hub.until_it_is(id, "open").await?;
    hub.call("cover.open_cover", id, json!({})).await?;
    hub.until_it_is(id, "opening").await?;
    hub.call("cover.stop_cover", id, json!({})).await?;
    hub.until_it_is(id, "open").await?;
    hub.call("cover.set_cover_position", id, json!({"position": 10}))
        .await?;
    hub.until_it_is(id, "closing").await?;
    hub.call(
        "cover.set_cover_tilt_position",
        id,
        json!({"tilt_position": 70}),
    )
    .await?;
    hub.until_it_has(id, "current_tilt_position", json!(70))
        .await?;
    hub.call("cover.close_cover_tilt", id, json!({})).await?;
    hub.until_it_has(id, "current_tilt_position", json!(0))
        .await?;
    hub.call("cover.open_cover_tilt", id, json!({})).await?;
    hub.until_it_has(id, "current_tilt_position", json!(100))
        .await?;
    assert_eq!(
        blind.asked_for("Cover.GoToPosition"),
        [
            json!({"id": 0, "pos": 10}),
            json!({"id": 0, "slat_pos": 70}),
            json!({"id": 0, "slat_pos": 0}),
            json!({"id": 0, "slat_pos": 100}),
        ]
    );
    hub.call("cover.stop_cover_tilt", id, json!({})).await?;
    hub.call("cover.close_cover", id, json!({})).await?;
    assert_eq!(blind.asked_for("Cover.Stop").len(), 2);
    assert_eq!(blind.asked_for("Cover.Close"), [json!({"id": 0})]);
    hub.stop().await
}

#[tokio::test]
async fn a_blind_that_is_stopped_does_not_go_on_later() -> TestResult {
    let blind = Modern::plug_in(blind()).await?;
    let hub = Hub::with(vec![blind.told()?])?;
    let id = "cover.bedroom";
    hub.until_it_is(id, "open").await?;
    let slow = Fault::Slow(Duration::from_millis(200));
    blind.with(|model| model.answers.insert("Cover.Open".to_owned(), slow));
    let ask = |service: &str, mut data: Value| {
        data["entity_id"] = json!(id);
        call(hub.home.clone(), service.to_owned(), data)
    };
    let later = |millis| tokio::time::sleep(Duration::from_millis(millis));
    let answers = tokio::join!(
        ask("cover.open_cover", json!({})),
        async {
            later(50).await;
            ask("cover.set_cover_position", json!({"position": 80})).await
        },
        async {
            later(70).await;
            ask("cover.set_cover_tilt_position", json!({"tilt_position": 5})).await
        },
        async {
            later(100).await;
            ask("cover.stop_cover", json!({})).await
        },
    );
    for answer in <[_; 4]>::from(answers) {
        answer?;
    }
    // Both wishes were still waiting when somebody pressed stop.
    assert_eq!(blind.asked_for("Cover.GoToPosition"), Vec::<Value>::new());
    assert_eq!(blind.asked_for("Cover.Stop").len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn a_blind_that_moves_is_asked_now_and_then() -> TestResult {
    let blind = Modern::plug_in(blind()).await?;
    let mut config = settings(vec![blind.told()?])?;
    config.pace.moving = Duration::from_millis(300);
    let hub = Hub::set_up(config)?;
    hub.until_it_is("cover.bedroom", "open").await?;
    blind.changes("cover:0", json!({"state": "opening"}));
    hub.until_it_is("cover.bedroom", "opening").await?;
    assert_eq!(blind.asked_for("Cover.GetStatus"), [] as [Value; 0]);
    let started = std::time::Instant::now();
    blind.is_asked("Cover.GetStatus", 3).await?;
    assert!(started.elapsed() >= Duration::from_millis(600));
    hub.stop().await
}

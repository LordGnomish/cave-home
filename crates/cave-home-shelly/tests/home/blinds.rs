// SPDX-License-Identifier: Apache-2.0
//! Blinds, with and without a position, and their slats.

use crate::modern::{Model, Modern};
use crate::support::{Hub, TestResult};
use serde_json::json;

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
        })
    );
    assert_eq!(
        hub.state("sensor.bedroom_energy").as_deref(),
        Some("0.0120")
    );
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
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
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

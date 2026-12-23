// SPDX-License-Identifier: Apache-2.0
//! Any other bridge, by a table in the settings.

use crate::support::{Hub, TestResult, quick};
use cave_home_hvac::home::Table;
use serde_json::json;

/// A box on the wall that takes the wish of the electricity supply, and says
/// how things are only when they change.
fn table() -> serde_json::Result<Table> {
    serde_json::from_value(json!({
        "id": "cellar",
        "name": "Cellar",
        "values": [
            {
                "value": "smart_grid", "topic": "cellar/sg",
                "words": { "lock": "blocked", "none": "normal", "please": "recommended", "must": "forced" },
                "command": { "topic": "cellar/sg/set" },
            },
            {
                "value": "wanted_temperature", "topic": "cellar/room", "field": "set", "times": 0.1,
                "command": { "topic": "cellar/room/set", "payload": "{\"set\":{value}}", "min": 10, "max": 25, "step": 0.5 },
            },
            { "value": "room_temperature", "topic": "cellar/room", "field": "is", "times": 0.1 },
            {
                "value": "mode", "topic": "cellar/mode",
                "words": { "0": "off", "1": "heat" }, "command": { "topic": "cellar/mode/set" },
            },
            {
                "value": "program", "topic": "cellar/program",
                "words": { "a": "comfort", "b": "eco", "c": "sleep" }, "command": { "topic": "cellar/program/set" },
            },
            { "value": "compressor", "topic": "cellar/runs" },
            { "value": "compressor", "part": 1, "topic": "cellar/runs2" },
        ],
    }))
}

#[tokio::test]
async fn a_bridge_of_ones_own_is_described_in_a_table() -> TestResult {
    let mut hub = Hub::empty().await?;
    hub.look_after(vec![table()?], quick()).await?;
    let mut box_ = hub.server.local_client("box").await?;
    box_.subscribe("cellar/+/set").await?;
    for (topic, says) in [
        ("cellar/sg", "none"),
        ("cellar/room", r#"{"set": 210, "is": 204}"#),
        // The table says 1, and that is the same number.
        ("cellar/mode", "1.0"),
        ("cellar/program", "a"),
        ("cellar/runs", "true"),
        ("cellar/runs2", "0"),
    ] {
        hub.says(topic, says).await?;
    }
    let heating = "climate.cellar_heating";
    hub.until_it_is(heating, "heat").await?;
    hub.until_it_has(heating, "preset_mode", json!("comfort"))
        .await?;
    let looks = hub.attributes(heating);
    assert_eq!(looks["temperature"], json!(21.0));
    assert_eq!(looks["current_temperature"], json!(20.4));
    assert_eq!(looks["preset_modes"], json!(["comfort", "eco", "sleep"]));
    assert_eq!(looks["supported_features"], json!(1 | 16 | 128 | 256));
    let grid = "select.cellar_wish_of_the_electricity_supply";
    assert_eq!(
        hub.attribute(grid, "options"),
        json!(["blocked", "forced", "normal", "recommended"])
    );
    hub.until("both compressors", |hub| {
        let states = hub.shown();
        states
            .iter()
            .filter(|(id, _)| id.starts_with("binary_sensor.cellar_compressor"))
            .count()
            == 2
    })
    .await?;
    for (service, entity, data, topic, payload) in [
        (
            "climate.set_temperature",
            heating,
            json!({ "temperature": 22.5 }),
            "cellar/room/set",
            r#"{"set":225}"#,
        ),
        (
            "climate.set_preset_mode",
            heating,
            json!({ "preset_mode": "eco" }),
            "cellar/program/set",
            "b",
        ),
        (
            "climate.turn_off",
            heating,
            json!({}),
            "cellar/mode/set",
            "0",
        ),
        (
            "select.select_option",
            grid,
            json!({ "option": "forced" }),
            "cellar/sg/set",
            "must",
        ),
        // The wish of the supply is the way to more heat, if there is one.
        (
            "switch.turn_on",
            "switch.cellar_extra_heat",
            json!({}),
            "cellar/sg/set",
            "please",
        ),
    ] {
        hub.call(service, entity, data).await?;
        let heard = box_.next().await.ok_or("the broker has ended")?;
        assert_eq!(
            (heard.topic.as_str(), &heard.payload[..]),
            (topic, payload.as_bytes())
        );
        assert!(!heard.retained);
    }
    // Only the box says how it is.
    assert_eq!(hub.state(grid).as_deref(), Some("normal"));
    assert_eq!(
        hub.state("switch.cellar_extra_heat").as_deref(),
        Some("off")
    );
    hub.says("cellar/sg", "please").await?;
    hub.until_it_is("switch.cellar_extra_heat", "on").await?;
    hub.call("switch.turn_off", "switch.cellar_extra_heat", json!({}))
        .await?;
    let heard = box_.next().await.ok_or("the broker has ended")?;
    // What somebody has chosen last, though the box has never said so.
    assert_eq!(&heard.payload[..], b"must");
    hub.stop().await
}

/// Somebody wishes for more heat twice while the supply has a wish of its own.
#[tokio::test]
async fn the_wish_of_the_supply_comes_back_as_it_was() -> TestResult {
    let mut hub = Hub::empty().await?;
    hub.look_after(vec![table()?], quick()).await?;
    let mut box_ = hub.server.local_client("box").await?;
    box_.subscribe("cellar/sg/set").await?;
    let extra = "switch.cellar_extra_heat";
    hub.says("cellar/sg", "must").await?;
    hub.until_it_is(extra, "off").await?;
    hub.call("switch.turn_on", extra, json!({})).await?;
    let heard = box_.next().await.ok_or("the broker has ended")?;
    assert_eq!(&heard.payload[..], b"please");
    hub.says("cellar/sg", "please").await?;
    hub.until_it_is(extra, "on").await?;
    // A rule may say so every few minutes. It is that way already.
    hub.call("switch.turn_on", extra, json!({})).await?;
    hub.call("switch.turn_off", extra, json!({})).await?;
    let heard = box_.next().await.ok_or("the broker has ended")?;
    assert_eq!(&heard.payload[..], b"must");
    hub.stop().await
}

/// A sensor that has only a few states has no others, whatever the bridge says.
#[tokio::test]
async fn a_word_that_means_nothing_here_is_not_shown() -> TestResult {
    let mut hub = Hub::empty().await?;
    let table = json!({ "id": "x", "values": [{ "value": "activity", "topic": "x/does" }] });
    hub.look_after(vec![serde_json::from_value(table)?], quick())
        .await?;
    let activity = "sensor.heat_pump_activity";
    hub.says("x/does", "cooling").await?;
    hub.until_it_is(activity, "cooling").await?;
    hub.says("x/does", "humming").await?;
    hub.until_it_is(activity, "unknown").await?;
    hub.stop().await
}

#[test]
fn a_mistake_in_a_table_is_named() -> TestResult {
    let wrong = |values: serde_json::Value| -> Result<String, crate::support::TestError> {
        let table: Table = serde_json::from_value(json!({ "id": "x", "values": values }))?;
        Ok(table.check().err().ok_or("it is accepted")?.to_string())
    };
    let command = json!({ "topic": "x/set" });
    let hours = json!([{ "value": "compressor_hours", "topic": "x", "command": command }]);
    assert!(wrong(hours)?.contains("compressor_hours"));
    assert!(wrong(json!([{ "value": "outside_temperature", "topic": "" }]))?.contains("no topic"));
    let fixed = json!({ "topic": "x/set", "payload": "go" });
    let fixed = wrong(json!([{ "value": "quiet", "topic": "x", "command": fixed }]))?;
    assert!(fixed.contains("which value"), "{fixed}");
    let unknown = json!({ "id": "x", "values": [{ "value": "colour", "topic": "x" }] });
    assert!(serde_json::from_value::<Table>(unknown).is_err());
    Ok(())
}

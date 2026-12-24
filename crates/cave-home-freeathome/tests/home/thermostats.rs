// SPDX-License-Identifier: Apache-2.0
//! Room temperature controllers and thermostats on radiators.

use crate::support::{House, TestResult};
use serde_json::{Value, json};

#[tokio::test]
async fn a_thermostat_looks_as_in_home_assistant() -> TestResult {
    let house = House::start().await?;
    let names = [
        "hvac_modes",
        "min_temp",
        "max_temp",
        "target_temp_step",
        "temperature_unit",
        "preset_modes",
        "supported_features",
        "current_temperature",
        "temperature",
        "preset_mode",
        "hvac_action",
        "heating",
        "cooling",
    ];
    let shown = |id: &str| house.attributes(id, &names);
    assert_eq!(
        shown("climate.living_room_heating"),
        json!({
            "hvac_modes": ["heat_cool", "off"], "min_temp": 7.0, "max_temp": 35.0,
            "target_temp_step": 0.5, "temperature_unit": "°C", "preset_modes": ["none", "eco"], "supported_features": 401,
            "current_temperature": 21.0, "temperature": 21.5, "preset_mode": "none",
            "hvac_action": "heating", "heating": 35.0, "cooling": 0.0,
        })
    );
    let bedroom = shown("climate.bedroom_heating");
    assert_eq!(bedroom["preset_mode"], "eco");
    assert_eq!(bedroom["hvac_action"], "idle");
    let bath = shown("climate.bath_radiator");
    assert_eq!(bath["hvac_modes"], json!(["heat", "off"]));
    assert_eq!(bath["hvac_action"], "off");
    assert_eq!(bath["temperature"], Value::Null);
    assert_eq!(bath["current_temperature"], 22.0);
    house.stop().await
}

/// What a thermostat does, by what it says about how it works.
#[tokio::test]
async fn a_thermostat_says_what_it_does() -> TestResult {
    let house = House::start().await?;
    let id = "climate.living_room_heating";
    for (indication, heating, cooling, action) in [
        ("33", "35", "0", json!("heating")),
        ("33", "0", "40", json!("idle")),
        ("1", "0", "40", json!("cooling")),
        ("1", "20", "0", json!("idle")),
        ("97", "20", "0", json!("idle")),
        ("?", "20", "10", json!("heating")),
        ("?", "10", "20", json!("cooling")),
        ("?", "10", "10", json!("idle")),
        ("?", "?", "?", Value::Null),
    ] {
        house.point.says("Living room heating", 54, indication)?;
        house.point.says("Living room heating", 48, heating)?;
        house.point.says("Living room heating", 50, cooling)?;
        house.until_heard().await?;
        assert_eq!(
            house.attribute(id, "hvac_action"),
            action,
            "{indication} {heating} {cooling}"
        );
    }
    house.stop().await
}

#[tokio::test]
async fn a_radiator_heats_or_does_not() -> TestResult {
    let house = House::start().await?;
    let id = "climate.bath_radiator";
    let data = json!({ "hvac_mode": "heat" });
    house.call("climate.set_hvac_mode", id, data).await?;
    house.until_state(id, "heat").await?;
    house.until_has(id, "hvac_action", &json!("idle")).await?;
    house.until_has(id, "temperature", &json!(23.0)).await?;
    house.point.says("Bath radiator", 333, "12")?;
    house
        .until_has(id, "hvac_action", &json!("heating"))
        .await?;
    house.point.says("Bath radiator", 333, "0")?;
    house.until_has(id, "hvac_action", &json!("idle")).await?;
    house.point.says("Bath radiator", 331, "1")?;
    house
        .until_has(id, "hvac_action", &json!("heating"))
        .await?;
    let data = json!({ "hvac_mode": "cool" });
    let why = house.refused("climate.set_hvac_mode", id, data).await?;
    assert!(why.contains("takes `heat`, `off`"), "{why}");
    house.stop().await
}

#[tokio::test]
async fn a_thermostat_takes_commands() -> TestResult {
    let house = House::start().await?;
    let id = "climate.living_room_heating";
    for (service, data, written) in [
        (
            "climate.set_temperature",
            json!({ "temperature": 20 }),
            vec![(320, "20.0")],
        ),
        (
            "climate.set_temperature",
            json!({ "temperature": "21.3" }),
            vec![(320, "21.5")],
        ),
        ("climate.turn_off", Value::Null, vec![(66, "0")]),
        (
            "climate.set_temperature",
            json!({ "temperature": 19.5, "hvac_mode": "heat_cool" }),
            vec![(66, "1"), (320, "19.5")],
        ),
        (
            "climate.set_preset_mode",
            json!({ "preset_mode": "eco" }),
            vec![(58, "1")],
        ),
        (
            "climate.set_preset_mode",
            json!({ "preset_mode": "none" }),
            vec![(58, "0")],
        ),
        (
            "climate.set_hvac_mode",
            json!({ "hvac_mode": "off" }),
            vec![(66, "0")],
        ),
        ("climate.turn_on", Value::Null, vec![(66, "1")]),
    ] {
        let before = house.point.commands("Living room heating").len();
        house.call(service, id, data).await?;
        let all = house.point.commands("Living room heating");
        let new: Vec<_> = all[before..]
            .iter()
            .map(|(pairing, value)| (*pairing, value.as_str()))
            .collect();
        assert_eq!(new, written, "{service}");
    }
    house.until_has(id, "temperature", &json!(19.5)).await?;
    house.until_state(id, "heat_cool").await?;
    house.call("climate.toggle", id, Value::Null).await?;
    house.until_state(id, "off").await?;
    house.call("climate.toggle", id, Value::Null).await?;
    house.until_state(id, "heat_cool").await?;
    // The general services of the home reach it as well.
    house
        .call("homeassistant.turn_off", id, Value::Null)
        .await?;
    house.until_state(id, "off").await?;
    // With a temperature any mode may come along, also one it does not have.
    let before = house.point.commands("Living room heating").len();
    let data = json!({ "temperature": 20, "hvac_mode": "cool" });
    let why = house.refused("climate.set_temperature", id, data).await?;
    assert!(why.contains("cannot do that"), "{why}");
    assert_eq!(house.point.commands("Living room heating").len(), before);
    house.stop().await
}

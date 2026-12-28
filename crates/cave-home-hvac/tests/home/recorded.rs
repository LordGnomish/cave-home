// SPDX-License-Identifier: Apache-2.0
//! Heat pumps that somebody has: what the maker has said about them
//! (`tests/recordings`), in the home, next to what Home Assistant 2026.12.3 shows
//! for the same recordings.

use crate::maker::signed_in_to;
use crate::portal::{Model, winter};
use crate::support::{TestError, TestResult};
use serde_json::{Value, json};
use std::path::PathBuf;

fn read(folder: &str, name: &str) -> Result<Value, TestError> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings/home-assistant")
        .join(folder)
        .join(format!("{name}.json"));
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

fn recorded(name: &str) -> Result<Model, TestError> {
    let said = read("devices", name)?;
    let features = said["data"].as_array().ok_or("no features")?.clone();
    Ok(Model {
        features,
        ..winter()
    })
}

/// What both show of a heat pump: the end of the name here, and there.
const OF_ALL: [(&str, &str); 7] = [
    ("compressor_hours", "compressor_hours"),
    ("compressor_starts", "compressor_starts"),
    ("hot_water_temperature", "dhw_storage_temperature"),
    ("outside_temperature", "outside_temperature"),
    ("return_temperature", "return_temperature"),
    // The water of the heat pump itself, and that of a circuit.
    ("supply_temperature", "secondary_circuit_supply_temperature"),
    ("heating_water_temperature", "supply_temperature"),
];
const OF_THE_250A: [(&str, &str); 7] = [
    (
        "electricity_for_heating_this_year",
        "heating_electricity_consumption_this_year",
    ),
    (
        "electricity_for_heating_today",
        "heating_electricity_consumption_today",
    ),
    (
        "electricity_for_hot_water_this_year",
        "dhw_electricity_consumption_this_year",
    ),
    (
        "electricity_for_hot_water_today",
        "dhw_electricity_consumption_today",
    ),
    ("heat_for_hot_water_today", "dhw_heat_production_today"),
    ("heat_for_the_rooms_today", "heating_heat_production_today"),
    (
        "heat_from_each_unit_of_electricity_this_year",
        "seasonal_performance_factor",
    ),
];
const OF_THE_222G: [(&str, &str); 1] = [(
    "heat_from_each_unit_of_electricity",
    "coefficient_of_performance",
)];

/// Every number is the one of Home Assistant, in the same unit.
#[tokio::test]
async fn a_heat_pump_is_as_home_assistant_shows_it() -> TestResult {
    for (name, model, more) in [
        ("Vitocal250A", "model1", &OF_THE_250A[..]),
        ("Vitocal222G_Vitovent300W", "model2", &OF_THE_222G),
    ] {
        let (hub, _portal) = signed_in_to(recorded(name)?).await?;
        let theirs = read("shown", name)?;
        for (ours, there) in OF_ALL.iter().chain(more) {
            // This one has a name for each of its two circuits.
            let has_circuits = *ours == "heating_water_temperature" && model == "model2";
            let circuit = if has_circuits {
                "_heizkreis_heizung"
            } else {
                ""
            };
            let id = format!("sensor.e3_vitocal_250a_{ours}{circuit}");
            let there = &theirs[format!("sensor.{model}_{there}")];
            let state = there["state"].as_str().ok_or_else(|| format!("no {id}"))?;
            hub.until_it_is(&id, state).await?;
            let of_theirs = &there["attributes"];
            assert_eq!(
                hub.attribute(&id, "unit_of_measurement"),
                of_theirs["unit_of_measurement"],
                "{id}"
            );
            // Hours are a duration here, and nothing special there.
            if *ours != "compressor_hours" {
                assert_eq!(
                    hub.attribute(&id, "device_class"),
                    of_theirs["device_class"],
                    "{id}"
                );
            }
        }
        hub.stop().await?;
    }
    Ok(())
}

/// What the integration `vicare` makes of the same recording, by its source
/// (`components/vicare/climate.py`, `components/climate/entity.py`): there is no
/// recording of that. The room has no thermometer, so it is the water of the
/// circuit.
#[tokio::test]
async fn the_heating_is_as_home_assistant_makes_it() -> TestResult {
    let (hub, _portal) = signed_in_to(recorded("Vitocal250A")?).await?;
    let heating = "climate.e3_vitocal_250a_heating";
    hub.until_it_is(heating, "auto").await?;
    for (name, expected) in [
        ("temperature_unit", json!("°C")),
        ("temperature", json!(20.0)),
        ("current_temperature", json!(29.8)),
        ("target_temp_step", json!(1.0)),
        ("hvac_modes", json!(["off", "auto"])),
        ("preset_modes", json!(["comfort", "home", "sleep"])),
        ("preset_mode", json!("home")),
        ("heating_curve_slope", json!(0.6)),
        ("heating_curve_shift", json!(4.0)),
        ("supported_features", json!(1 | 16 | 128 | 256)),
    ] {
        assert_eq!(hub.attribute(heating, name), expected, "{name}");
    }
    hub.stop().await
}

/// The same for the hot water (`components/vicare/water_heater.py`,
/// `components/water_heater/entity.py`). There it has no temperature that it is to
/// have while the times of the hot water say that it is off.
#[tokio::test]
async fn the_hot_water_is_as_home_assistant_makes_it() -> TestResult {
    for (name, is_warm) in [("Vitocal250A", 46.8), ("Vitocal222G_Vitovent300W", 45.1)] {
        let model = recorded(name)?;
        let main = model.features.iter();
        let mut main = main.filter(|one| one["feature"] == "heating.dhw.temperature.main");
        let main = main.next().ok_or("no hot water")?;
        let is_to_be = main["properties"]["value"]["value"].as_f64();
        let (hub, _portal) = signed_in_to(model).await?;
        let water = "water_heater.e3_vitocal_250a_hot_water";
        hub.until_it_is(water, "on").await?;
        for (name, expected) in [
            ("current_temperature", json!(is_warm)),
            ("temperature", json!(is_to_be)),
            ("min_temp", json!(10.0)),
            ("max_temp", json!(60.0)),
            ("temperature_unit", json!("°C")),
            ("supported_features", json!(1)),
        ] {
            assert_eq!(hub.attribute(water, name), expected, "{name}");
        }
        hub.stop().await?;
    }
    Ok(())
}

/// The heat pump of one circuit takes the commands under the names it has given
/// them itself: `normalHeating` and not `normal`.
#[tokio::test]
async fn a_heat_pump_is_told_what_it_understands() -> TestResult {
    let (hub, portal) = signed_in_to(recorded("Vitocal250A")?).await?;
    let heating = "climate.e3_vitocal_250a_heating";
    hub.until_it_is(heating, "auto").await?;
    hub.until_it_has(heating, "temperature", json!(20.0))
        .await?;
    portal.with(|model| model.commands.clear());
    let warmer = json!({ "temperature": 21 });
    hub.call("climate.set_temperature", heating, warmer).await?;
    let program = "heating.circuits.0.operating.programs.normalHeating/setTemperature";
    let expected = json!({ "targetTemperature": 21.0 });
    assert_eq!(portal.commands(), [(program.to_owned(), expected)]);
    // It takes no more than it has said.
    let hotter = json!({ "temperature": 40 });
    hub.refused("climate.set_temperature", heating, hotter)
        .await?;
    assert_eq!(portal.commands().len(), 1);
    hub.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! Meters for one phase and for three.

use crate::modern::{Model, Modern};
use crate::support::{Hub, TestResult};
use serde_json::{Value, json};

fn cellar() -> Model {
    let phase = |letter: &str, power: f64| {
        let named = |name: &str| format!("{letter}_{name}");
        json!({
            named("act_power"): power, named("aprt_power"): 480.0, named("pf"): 0.98,
            named("voltage"): 230.5, named("current"): 2.1, named("freq"): 50.0,
        })
    };
    let mut status = json!({
        "n_current": null, "total_act_power": 900.5, "total_aprt_power": 1440.0,
        "total_current": 6.3,
    });
    let mut data = json!({"total_act": 5_000_000.0, "total_act_ret": 1500.0});
    for (letter, power) in [("a", 450.5), ("b", -120.0), ("c", 570.0)] {
        for (name, value) in phase(letter, power).as_object().into_iter().flatten() {
            status[name] = value.clone();
        }
        data[format!("{letter}_total_act_energy")] = json!(1000.0);
        data[format!("{letter}_total_act_ret_energy")] = json!(0.0);
    }
    Model::new("shellypro3em", "SPEM-003CEBEU", "00005E005341")
        .called("Cellar")
        .having("em:0", json!({"name": "ignored"}), status)
        .having("emdata:0", json!({}), data)
}

#[tokio::test]
async fn a_meter_has_a_part_for_each_phase() -> TestResult {
    let cellar = Modern::plug_in(cellar()).await?;
    let hub = Hub::with(vec![cellar.told()?])?;
    hub.until_it_is("sensor.cellar_power", "900.5").await?;
    for (id, state) in [
        ("sensor.cellar_energy", "5000.0000"),
        ("sensor.cellar_energy_returned", "1.5000"),
        ("sensor.cellar_current", "6.3"),
        ("sensor.cellar_phase_a_power", "450.5"),
        ("sensor.cellar_phase_b_power", "-120.0"),
        ("sensor.cellar_phase_c_voltage", "230.5"),
        ("sensor.cellar_phase_c_power_factor", "0.98"),
        ("sensor.cellar_phase_a_energy", "1.0000"),
    ] {
        assert_eq!(hub.state(id).as_deref(), Some(state), "{id}");
    }
    let factor = hub.attributes("sensor.cellar_phase_c_power_factor");
    assert_eq!(factor["device_class"], json!("power_factor"));
    assert_eq!(factor["unit_of_measurement"], json!(null));
    // Nobody measures the neutral wire here.
    assert_eq!(hub.state("sensor.cellar_neutral_current"), None);
    assert_eq!(hub.home.devices().list().len(), 4);
    let entity = hub.home.entities().get("sensor.cellar_phase_b_power");
    let entity = entity.ok_or("no phase")?;
    assert_eq!(entity.unique_id, "00005E005341-em:0-b_act_power");
    let device = entity.device_id.and_then(|id| hub.home.devices().get(&id));
    let device = device.ok_or("no device")?;
    let own = ("shelly".to_owned(), "00005E005341-em:0-b".to_owned());
    assert!(
        device.identifiers.contains(&own),
        "{:?}",
        device.identifiers
    );
    cellar.changes("em:0", json!({"b_act_power": 75.0}));
    hub.until_it_is("sensor.cellar_phase_b_power", "75.0")
        .await?;
    assert_eq!(
        hub.attribute("sensor.cellar_phase_b_power", "device_class"),
        json!("power")
    );
    hub.stop().await
}

#[tokio::test]
async fn single_meters_in_one_box_are_parts_of_it() -> TestResult {
    let meter = |power: f64| json!({"act_power": power, "voltage": 229.0, "pf": 1.0});
    let model = Model::new("shellyproem50", "SPEM-002CEBEU50", "00005E005342")
        .called("Garage")
        .having("em1:0", json!({"name": "Car"}), meter(7200.0))
        .having("em1:1", json!({"name": null}), meter(35.0))
        .having(
            "em1data:0",
            json!({}),
            json!({"total_act_energy": 250_000.0}),
        )
        .having(
            "em1data:1",
            json!({}),
            json!({"total_act_energy": Value::Null}),
        );
    let garage = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![garage.told()?])?;
    hub.until_it_is("sensor.car_power", "7200.0").await?;
    hub.until_it_is("sensor.garage_energy_meter_1_power", "35.0")
        .await?;
    assert_eq!(hub.state("sensor.car_energy").as_deref(), Some("250.0000"));
    assert_eq!(
        hub.state("sensor.garage_energy_meter_1_energy").as_deref(),
        Some("unknown")
    );
    hub.stop().await
}

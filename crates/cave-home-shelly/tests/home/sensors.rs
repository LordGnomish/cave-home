// SPDX-License-Identifier: Apache-2.0
//! Sensors at devices that are always awake, thermostats and valves.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult, impatient, settings};
use cave_home_shelly::ShellyConfig;
use serde_json::json;

#[tokio::test]
async fn several_sensors_of_a_kind_are_told_apart() -> TestResult {
    let model = Model::new("shellyplus1", "SNSW-001X16EU", "00005E005351")
        .called("Tank")
        .having("switch:0", json!({"name": null}), json!({"output": false}))
        .having(
            "temperature:100",
            json!({"name": "Top"}),
            json!({"tC": 61.5, "tF": 142.7}),
        )
        .having(
            "temperature:101",
            json!({"name": null}),
            json!({"tC": 38.0, "tF": 100.4}),
        )
        .having("humidity:100", json!({"name": null}), json!({"rh": 47.1}))
        .having(
            "voltmeter:100",
            json!({"name": null}),
            json!({"voltage": 4.32}),
        );
    let tank = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![tank.told()?])?;
    hub.until_it_is("sensor.tank_top_temperature", "61.5")
        .await?;
    hub.until_it_is("sensor.tank_temperature_2", "38.0").await?;
    hub.until_it_is("sensor.tank_humidity", "47.1").await?;
    hub.until_it_is("sensor.tank_voltage", "4.32").await?;
    // A cable that has come off: the device does not know it any more.
    tank.changes("temperature:101", json!({"tC": null, "tF": null}));
    hub.until_it_is("sensor.tank_temperature_2", "unknown")
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn somebody_in_the_room_is_noticed() -> TestResult {
    let model = Model::new("shellypresenceg4", "S4SN-0U61X", "00005E005352")
        .called("Study")
        .having(
            "presence",
            json!({"enable": true}),
            json!({"num_objects": 0}),
        )
        .having(
            "presencezone:200",
            json!({"name": "Desk", "enable": true}),
            json!({"value": false, "num_objects": 0}),
        )
        .having(
            "illuminance:0",
            json!({"name": null}),
            json!({"lux": 140, "illumination": "twilight"}),
        );
    let study = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![study.told()?])?;
    hub.until_it_is("binary_sensor.study_presence", "off")
        .await?;
    study.changes("presence", json!({"num_objects": 1}));
    study.changes("presencezone:200", json!({"value": true, "num_objects": 1}));
    hub.until_it_is("binary_sensor.study_presence", "on")
        .await?;
    hub.until_it_is("binary_sensor.study_desk_presence", "on")
        .await?;
    let class = hub.attribute("binary_sensor.study_desk_presence", "device_class");
    assert_eq!(class, json!("occupancy"));
    assert_eq!(
        hub.state("sensor.study_light_level").as_deref(),
        Some("140")
    );
    assert_eq!(
        hub.state("sensor.study_brightness_level").as_deref(),
        Some("twilight")
    );
    hub.stop().await
}

#[tokio::test]
async fn a_thermostat_on_the_wall_is_one() -> TestResult {
    let model = Model::new("shellywalldisplay", "SAWD-0A1XX10EU1", "00005E005353")
        .called("Living room")
        .having(
            "thermostat:0",
            json!({"type": "heating"}),
            json!({"enable": true, "target_C": 21.5, "current_C": 20.0, "output": true}),
        )
        .having("humidity:0", json!({}), json!({"rh": 44.0}))
        .having("switch:0", json!({"name": null}), json!({"output": true}));
    let mut model = model;
    model.status["sys"]["relay_in_thermostat"] = json!(true);
    let display = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![display.told()?])?;
    hub.until_it_is("climate.living_room_thermostat", "heat")
        .await?;
    let shown = hub.attributes("climate.living_room_thermostat");
    for (name, value) in [
        ("hvac_modes", json!(["off", "heat"])),
        ("temperature", json!(21.5)),
        ("current_temperature", json!(20.0)),
        ("current_humidity", json!(44.0)),
        ("hvac_action", json!("heating")),
        ("min_temp", json!(5.0)),
        ("max_temp", json!(35.0)),
        ("supported_features", json!(385)),
    ] {
        assert_eq!(shown[name], value, "{name}");
    }
    // The relay is that of the thermostat, and nobody else switches it.
    assert_eq!(hub.state("switch.living_room"), None);
    display.changes("thermostat:0", json!({"enable": false, "output": false}));
    hub.until_it_is("climate.living_room_thermostat", "off")
        .await?;

    let id = "climate.living_room_thermostat";
    hub.call("climate.turn_on", id, json!({})).await?;
    hub.until_it_is(id, "heat").await?;
    hub.call("climate.turn_off", id, json!({})).await?;
    hub.until_it_is(id, "off").await?;
    let warm = json!({"temperature": 23, "hvac_mode": "heat"});
    hub.call("climate.set_temperature", id, warm).await?;
    hub.until_it_has(id, "temperature", json!(23.0)).await?;
    hub.until_it_is(id, "heat").await?;
    assert_eq!(
        display.asked_for("Thermostat.SetConfig"),
        [
            json!({"config": {"id": 0, "enable": true}}),
            json!({"config": {"id": 0, "enable": false}}),
            json!({"config": {"id": 0, "enable": true}}),
            json!({"config": {"id": 0, "target_C": 23.0}}),
        ]
    );
    for (service, data) in [
        ("climate.set_temperature", json!({"temperature": 60})),
        ("climate.set_hvac_mode", json!({"hvac_mode": "cool"})),
        ("climate.set_preset_mode", json!({"preset_mode": "eco"})),
    ] {
        hub.refused(service, id, data).await?;
    }
    assert_eq!(display.asked_for("Thermostat.SetConfig").len(), 4);
    hub.stop().await
}

#[tokio::test]
async fn a_valve_behind_a_gateway_is_a_device_of_its_own() -> TestResult {
    let mut model = Model::new("shellyblugwg3", "S3GW-1DBT001", "00005E005354").called("Gateway");
    model.components = vec![json!({
        "key": "blutrv:200",
        "config": {"id": 200, "addr": "00:00:5e:00:53:55", "name": "Bath radiator"},
        "status": {
            "id": 200, "target_C": 19.0, "current_C": 18.2, "pos": 40, "battery": 88,
            "errors": ["not_calibrated"], "fw_ver": "v1.2.10",
        },
        "attrs": {"flags": 0, "model_id": 8},
    })];
    let gateway = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![gateway.told()?])?;
    hub.until_it_is("climate.bath_radiator", "heat").await?;
    let shown = hub.attributes("climate.bath_radiator");
    assert_eq!(
        (
            &shown["temperature"],
            &shown["current_temperature"],
            &shown["hvac_action"]
        ),
        (&json!(19.0), &json!(18.2), &json!("heating"))
    );
    assert_eq!(
        hub.state("sensor.bath_radiator_battery").as_deref(),
        Some("88")
    );
    assert_eq!(
        hub.state("sensor.bath_radiator_valve_position").as_deref(),
        Some("40")
    );
    let raw = hub.state("binary_sensor.bath_radiator_calibration");
    assert_eq!(raw.as_deref(), Some("on"));
    let entity = hub
        .home
        .entities()
        .get("climate.bath_radiator")
        .ok_or("no valve")?;
    assert_eq!(entity.unique_id, "00:00:5e:00:53:55-blutrv:200");
    let address = "00:00:5e:00:53:55";
    assert_eq!(
        hub.device("climate.bath_radiator")?,
        json!({
            "config_entries": ["shelly"], "identifiers": [["shelly", address]],
            "connections": [["bluetooth", address]], "manufacturer": "Shelly",
            "model": "Shelly BLU TRV", "name": "Bath radiator", "sw_version": "v1.2.10",
            "part_of": "Gateway",
        })
    );
    assert_eq!(shown["supported_features"], json!(257));
    gateway.changes("blutrv:200", json!({"current_C": 19.1, "pos": 0}));
    hub.until_it_has("climate.bath_radiator", "hvac_action", json!("idle"))
        .await?;
    let id = "climate.bath_radiator";
    let warm = json!({"temperature": 22.5});
    hub.call("climate.set_temperature", id, warm).await?;
    hub.until_it_has(id, "temperature", json!(22.5)).await?;
    assert_eq!(
        gateway.asked_for("BluTRV.Call"),
        [json!({
            "id": 200, "method": "Trv.SetTarget", "params": {"id": 0, "target_C": 22.5},
        })]
    );
    // It is always on, so there is nothing to do.
    let mode = json!({"hvac_mode": "heat"});
    hub.call("climate.set_hvac_mode", id, mode).await?;
    hub.call("climate.turn_on", id, json!({})).await?;
    assert_eq!(gateway.asked_for("BluTRV.Call").len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn a_valve_takes_its_time() -> TestResult {
    let mut model = Model::new("shellyblugwg3", "S3GW-1DBT001", "00005E005355").called("Gateway");
    let valve = |id: u64, name: &str| {
        json!({
            "key": format!("blutrv:{id}"),
            "config": {"id": id, "addr": format!("00:00:5e:00:54:{}", id - 190), "name": name},
            "status": {"id": id, "target_C": 19.0, "current_C": 18.2, "pos": 0, "battery": 88},
        })
    };
    model.components = vec![valve(200, "Hall"), valve(201, "Attic")];
    // This one follows nobody at the moment, which only the valve knows.
    model.components[1]["remote"] = json!({"enable": false});
    let gateway = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![gateway.told()?])?
    })?;
    hub.until_it_is("climate.hall", "heat").await?;
    hub.until_it_is("climate.attic", "heat").await?;
    assert_eq!(hub.attribute("climate.hall", "temperature"), json!(19.0));
    assert_eq!(hub.attribute("climate.attic", "temperature"), json!(null));
    // It sleeps, and answers later than others may.
    let slow = Fault::Slow(impatient().answer * 2);
    gateway.with(|model| model.answers.insert("BluTRV.Call".to_owned(), slow));
    let warm = json!({"temperature": 21});
    hub.call("climate.set_temperature", "climate.hall", warm)
        .await?;
    hub.until_it_has("climate.hall", "temperature", json!(21.0))
        .await?;
    hub.stop().await
}

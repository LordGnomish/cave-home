// SPDX-License-Identifier: Apache-2.0
//! A heat pump that `Open3E` brings to the broker: what the home shows of it, and
//! what it is told.

use crate::support::{Changes, Hub, TestResult, call, quick};
use crate::vitocal::{Vitocal, winter, word};
use cave_home_hub::Clock;
use cave_home_hvac::Lang;
use cave_home_hvac::home::Open3e;
use serde_json::{Value, json};

pub const HEATING: &str = "climate.heat_pump_heating";
pub const HOT_WATER: &str = "number.heat_pump_hot_water_target_temperature";

#[tokio::test]
async fn the_home_shows_what_the_heat_pump_does() -> TestResult {
    for is_json in [false, true] {
        let hub = Hub::with_open3e().await?;
        let mut model = winter();
        model.is_json = is_json;
        let pump = Vitocal::connect(hub.address, model).await?;
        for (entity, state) in [
            ("sensor.heat_pump_outside_temperature", "-3.5"),
            ("sensor.heat_pump_supply_temperature", "31.4"),
            ("sensor.heat_pump_return_temperature", "27.9"),
            ("sensor.heat_pump_hot_water_temperature", "46.2"),
            (HOT_WATER, "47"),
            ("binary_sensor.heat_pump_hot_water_being_heated", "off"),
            ("binary_sensor.heat_pump_compressor", "on"),
            ("binary_sensor.heat_pump_defrosting", "off"),
            ("binary_sensor.heat_pump_fault", "off"),
            ("sensor.heat_pump_compressor_starts", "1412"),
            ("sensor.heat_pump_compressor_hours", "6120"),
            ("sensor.heat_pump_compressor_speed", "42"),
            ("sensor.heat_pump_electricity_use", "1150"),
            ("sensor.heat_pump_heat_output", "4300"),
            ("sensor.heat_pump_activity", "heating"),
            // 45 and 9 out of 12 and 3; 9000 and 2200 out of 2100 and 700.
            (
                "sensor.heat_pump_heat_from_each_unit_of_electricity_today",
                "3.6",
            ),
            (
                "sensor.heat_pump_heat_from_each_unit_of_electricity_this_year",
                "4",
            ),
            ("sensor.heat_pump_wish_of_the_electricity_supply", "normal"),
            ("switch.heat_pump_quiet_times", "off"),
            ("button.heat_pump_hot_water_now", "unknown"),
            ("switch.heat_pump_extra_heat", "off"),
            (HEATING, "auto"),
        ] {
            hub.until_it_is(entity, state).await?;
        }
        let power = hub.attributes("sensor.heat_pump_electricity_use");
        assert_eq!(
            power,
            json!({
                "friendly_name": "Heat pump Electricity use", "device_class": "power",
                "unit_of_measurement": "W", "state_class": "measurement",
            })
        );
        let energy = "sensor.heat_pump_electricity_for_heating_today";
        assert_eq!(hub.attribute(energy, "state_class"), "total_increasing");
        assert_eq!(hub.attribute(energy, "unit_of_measurement"), "kWh");
        let fault = "binary_sensor.heat_pump_fault";
        assert_eq!(hub.attribute(fault, "device_class"), "problem");
        let limits = hub.attributes(HOT_WATER);
        assert_eq!(
            (&limits["min"], &limits["max"], &limits["step"]),
            (&json!(10.0), &json!(60.0), &json!(1.0))
        );
        pump.goes().await?;
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_heating_circuit_is_a_thermostat() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_has(HEATING, "hvac_action", json!("heating"))
        .await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    hub.until_it_has(HEATING, "heating_curve_shift", json!(2.0))
        .await?;
    hub.until_it_has(HEATING, "current_temperature", json!(30.8))
        .await?;
    let looks = hub.attributes(HEATING);
    assert_eq!(looks["hvac_modes"], json!(["off", "auto", "cool"]));
    assert_eq!(
        (&looks["min_temp"], &looks["max_temp"]),
        (&json!(3.0), &json!(30.0))
    );
    assert_eq!(looks["active_program"], "normal");
    // One temperature, on and off. No programme can be chosen this way.
    assert_eq!(looks["supported_features"], json!(1 | 128 | 256));
    assert_eq!(looks["heating_curve_slope"], json!(0.6));
    // There is one now, and it counts.
    pump.with(|model| {
        let room = json!({ "Actual": 20.6, "Error": 0 });
        model
            .points
            .insert(334, ("MixerOneCircuitRoomTemperatureSensor", room));
    });
    pump.changes(334, "/Error", json!(0));
    hub.until_it_has(HEATING, "current_temperature", json!(20.6))
        .await?;
    // At night another temperature counts.
    pump.changes(1415, "/State", word(1, "Heating Reduced"));
    hub.until_it_has(HEATING, "temperature", json!(18.0))
        .await?;
    // It melts its ice, and then makes hot water.
    pump.changes(2806, "/State", word(5, "De-icing"));
    hub.until_it_has(HEATING, "hvac_action", json!("defrosting"))
        .await?;
    hub.until_it_is("binary_sensor.heat_pump_defrosting", "on")
        .await?;
    pump.changes(2806, "/State", word(2, "Heating"));
    pump.changes(2320, "/Text", json!("Active"));
    hub.until_it_has(HEATING, "hvac_action", json!("idle"))
        .await?;
    pump.changes(1415, "/Mode", word(0, "Off"));
    hub.until_it_is(HEATING, "off").await?;
    hub.until_it_has(HEATING, "hvac_action", json!("off"))
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn several_circuits_are_told_apart() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let mut model = winter();
    for (number, name, value) in [
        (
            1416,
            "MixerTwoCircuitOperationState",
            json!({ "Mode": word(5, "Cooling"), "State": word(10, "Cooling Normal") }),
        ),
        (
            426,
            "MixerTwoCircuitRoomTemperatureSetpoint",
            json!({ "Comfort": 24.0, "Standard": 20.0, "Reduced": 16.0 }),
        ),
    ] {
        model.points.insert(number, (name, value));
    }
    let pump = Vitocal::connect(hub.address, model).await?;
    hub.until("two circuits", |hub| {
        let has = |text: &str| {
            let states = hub.home.states().all(None).into_iter();
            states
                .filter(|state| state.entity_id.starts_with("climate."))
                .any(|state| state.attributes["friendly_name"] == text)
        };
        has("Heat pump Heating 1") && has("Heat pump Heating 2")
    })
    .await?;
    let climates = hub.home.states().all(None).into_iter();
    let second = climates
        .filter(|state| state.entity_id.starts_with("climate."))
        .find(|state| state.attributes["friendly_name"] == "Heat pump Heating 2")
        .ok_or("no second circuit")?;
    hub.until_it_is(&second.entity_id, "cool").await?;
    hub.until_it_has(&second.entity_id, "temperature", json!(20.0))
        .await?;
    hub.call(
        "climate.set_temperature",
        &second.entity_id,
        json!({ "temperature": 21 }),
    )
    .await?;
    assert_eq!(pump.written(), [json!([["426.Standard", 21]])]);
    hub.stop().await
}

#[tokio::test]
async fn what_the_home_wants_is_written_and_shown_when_it_is_done() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    let once = "binary_sensor.heat_pump_hot_water_once";
    let quiet = "switch.heat_pump_quiet_times";
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(HEATING, "auto").await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    hub.until_it_is(once, "off").await?;
    hub.until_it_is(quiet, "off").await?;
    let wish = |mode: u8, required: &str| json!([[1006, { "OpMode": mode, "Required": required, "Unknown": "0000" }]]);
    for (service, entity, data, written, shows, state) in [
        (
            "number.set_value",
            HOT_WATER,
            json!({ "value": 50 }),
            json!([[396, 50]]),
            HOT_WATER,
            "50",
        ),
        (
            "button.press",
            "button.heat_pump_hot_water_now",
            json!({}),
            wish(2, "on"),
            once,
            "on",
        ),
        (
            "button.press",
            "button.heat_pump_end_hot_water_now",
            json!({}),
            wish(0, "off"),
            once,
            "off",
        ),
        (
            "switch.turn_on",
            quiet,
            json!({}),
            json!([["2540.Enabled", 1]]),
            quiet,
            "on",
        ),
        (
            "switch.turn_off",
            quiet,
            json!({}),
            json!([["2540.Enabled", 0]]),
            quiet,
            "off",
        ),
        (
            "climate.turn_off",
            HEATING,
            json!({}),
            json!([["1415.Mode", "Off"]]),
            HEATING,
            "off",
        ),
        (
            "climate.set_hvac_mode",
            HEATING,
            json!({ "hvac_mode": "cool" }),
            json!([["1415.Mode", "Cooling"]]),
            HEATING,
            "cool",
        ),
    ] {
        pump.with(|model| model.written.clear());
        hub.call(service, entity, data).await?;
        assert_eq!(pump.written(), [written], "{service}");
        // The answer came when the heat pump had said so.
        assert_eq!(hub.state(shows).as_deref(), Some(state), "{service}");
    }
    pump.with(|model| model.written.clear());
    let both = json!({ "temperature": 22.4, "hvac_mode": "auto" });
    hub.call("climate.set_temperature", HEATING, both).await?;
    // To the nearest half degree, and the mode first.
    let modes = [
        json!([["1415.Mode", "Heating"]]),
        json!([["424.Standard", 22.5]]),
    ];
    assert_eq!(pump.written(), modes);
    assert_eq!(hub.attribute(HEATING, "temperature"), json!(22.5));
    hub.stop().await
}

#[tokio::test]
async fn what_is_so_already_is_not_written() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(HEATING, "auto").await?;
    hub.call("number.set_value", HOT_WATER, json!({ "value": 47 }))
        .await?;
    hub.call(
        "climate.set_hvac_mode",
        HEATING,
        json!({ "hvac_mode": "auto" }),
    )
    .await?;
    assert_eq!(pump.written(), Vec::<Value>::new());
    hub.stop().await
}

#[tokio::test]
async fn a_slider_sends_one_value_when_it_rests() -> TestResult {
    let mut hub = Hub::empty().await?;
    let mut pace = quick();
    pace.rest = std::time::Duration::from_millis(500);
    pace.longest_rest = std::time::Duration::from_secs(60);
    hub.look_after(vec![Open3e::default().table()], pace)
        .await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    let mut changes = Changes::of(&hub.home);
    let calls: Vec<_> = (48..=58)
        .map(|value| {
            let home = hub.home.clone();
            tokio::spawn(async move {
                call(
                    home,
                    "number.set_value",
                    HOT_WATER,
                    json!({ "value": value }),
                )
                .await
            })
        })
        .collect();
    for call in calls {
        // Everybody hears what became of the last one.
        call.await??;
    }
    let written = pump.written();
    assert_eq!(written.len(), 1, "{written:?}");
    let last = written[0][0][1].as_f64().ok_or("no number")?;
    let states = changes.so_far(HOT_WATER);
    assert_eq!(states, [last.to_string()]);
    hub.stop().await
}

#[tokio::test]
async fn one_that_keeps_moving_is_sent_all_the_same() -> TestResult {
    let mut hub = Hub::empty().await?;
    let mut pace = quick();
    pace.rest = std::time::Duration::from_secs(600);
    pace.longest_rest = std::time::Duration::from_millis(300);
    hub.look_after(vec![Open3e::default().table()], pace)
        .await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.call("number.set_value", HOT_WATER, json!({ "value": 51 }))
        .await?;
    assert_eq!(pump.written(), [json!([[396, 51]])]);
    hub.stop().await
}

#[tokio::test]
async fn names_are_in_the_language_of_the_home() -> TestResult {
    for (language, name) in [
        (Lang::De, "Heat pump Warmwasser-Solltemperatur"),
        (Lang::Tr, "Heat pump Sıcak su hedef sıcaklığı"),
    ] {
        let mut hub = Hub::empty().await?;
        let mut config = hub.config(vec![Open3e::default().table()], quick()).await?;
        config.language = language;
        hub.start(config).await?;
        let pump = Vitocal::connect(hub.address, winter()).await?;
        hub.until(name, |hub| {
            let mut states = hub.home.states().all(None).into_iter();
            states.any(|state| state.attributes["friendly_name"] == name)
        })
        .await?;
        pump.goes().await?;
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn it_is_the_same_heat_pump_after_a_restart() -> TestResult {
    let mut hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.home.entities().rename(HOT_WATER, Some("Boiler"))?;
    hub.restart(Clock::system()).await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("unavailable"));
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    assert_eq!(hub.attribute(HOT_WATER, "friendly_name"), "Boiler");
    let devices = hub.home.devices().list();
    assert_eq!(devices.len(), 1);
    pump.goes().await?;
    hub.stop().await
}

/// The heat pump keeps what it is told in a memory that wears out.
#[tokio::test]
async fn there_is_a_pause_from_one_command_to_the_next() -> TestResult {
    let mut hub = Hub::empty().await?;
    let mut pace = quick();
    pace.between_writes = std::time::Duration::from_millis(600);
    hub.look_after(vec![Open3e::default().table()], pace)
        .await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    let quiet = "switch.heat_pump_quiet_times";
    hub.until_it_is(quiet, "off").await?;
    let began = std::time::Instant::now();
    for service in ["switch.turn_on", "switch.turn_off", "switch.turn_on"] {
        hub.call(service, quiet, json!({})).await?;
    }
    assert!(began.elapsed() >= std::time::Duration::from_millis(1200));
    assert_eq!(pump.written().len(), 3);
    hub.stop().await
}

/// A bridge says everything once a minute. The history of the home is not to be
/// filled with that.
#[tokio::test]
async fn what_is_the_same_as_before_is_not_reported_again() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    let mut repeated = Changes::repeated(&hub.home);
    let mut changed = Changes::of(&hub.home);
    for _ in 0..3 {
        pump.changes(396, "", json!(47.0));
    }
    pump.changes(396, "", json!(48.0));
    hub.until_it_is(HOT_WATER, "48").await?;
    assert_eq!(repeated.so_far(HOT_WATER), Vec::<String>::new());
    assert_eq!(changed.so_far(HOT_WATER), ["48"]);
    hub.stop().await
}

/// Off for the holidays, and on again after them: a house that was heated is not
/// cooled, in winter or in the summer after.
#[tokio::test]
async fn a_circuit_goes_on_again_as_it_was() -> TestResult {
    let both = "Parallel Operation: Heating Cooling";
    for was in ["Heating", both, "Cooling"] {
        for (service, data) in [
            ("climate.turn_on", json!({})),
            ("climate.toggle", json!({})),
            ("climate.set_hvac_mode", json!({ "hvac_mode": "auto" })),
        ] {
            let hub = Hub::with_open3e().await?;
            let mut model = winter();
            if let Some((_, circuit)) = model.points.get_mut(&1415) {
                circuit["Mode"] = word(1, was);
            }
            let pump = Vitocal::connect(hub.address, model).await?;
            let state = if was == "Cooling" { "cool" } else { "auto" };
            hub.until_it_is(HEATING, state).await?;
            hub.call("climate.turn_off", HEATING, json!({})).await?;
            hub.until_it_is(HEATING, "off").await?;
            hub.call(service, HEATING, data).await?;
            // Whoever says `auto` does not mean cooling.
            let is_auto = service.ends_with("hvac_mode") && was == "Cooling";
            let again = if is_auto { "Heating" } else { was };
            let last = pump.written().pop();
            assert_eq!(last, Some(json!([["1415.Mode", again]])), "{was} {service}");
            hub.stop().await?;
        }
    }
    Ok(())
}

/// The hub starts in summer, with a circuit that is off.
#[tokio::test]
async fn a_circuit_that_was_never_on_begins_with_heating() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let mut model = winter();
    if let Some((_, circuit)) = model.points.get_mut(&1415) {
        circuit["Mode"] = word(0, "Off");
    }
    let pump = Vitocal::connect(hub.address, model).await?;
    hub.until_it_is(HEATING, "off").await?;
    hub.call("climate.turn_on", HEATING, json!({})).await?;
    assert_eq!(pump.written(), [json!([["1415.Mode", "Heating"]])]);
    hub.stop().await
}

/// Somebody removes the target from the home, and a wish of their own gets its
/// name.
#[tokio::test]
async fn an_id_that_belongs_to_something_else_is_left_alone() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.home.remove_entity(HOT_WATER)?;
    let mine = cave_home_hub::NewEntity {
        platform: "test".to_owned(),
        unique_id: "mine".to_owned(),
        domain: "number".to_owned(),
        name: "Heat pump Hot water target temperature".to_owned(),
        device: None,
    };
    let mine = hub.home.add(mine, None)?;
    assert_eq!(mine.id().as_deref(), Some(HOT_WATER));
    mine.report("7", cave_home_hub::Attributes::new())?;
    pump.changes(396, "", json!(48.0));
    pump.changes(396, "", json!(49.0));
    let second = format!("{HOT_WATER}_2");
    hub.until_it_is(&second, "49").await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("7"));
    pump.goes().await?;
    hub.until_it_is(&second, "unavailable").await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("7"));
    hub.stop().await
}

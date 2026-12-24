// SPDX-License-Identifier: Apache-2.0
//! What does not go as it should between the home and a bridge.

use crate::bridge::{HEATING, HOT_WATER};
use crate::log::{Log, own};
use crate::support::{Changes, Hub, TestResult, impatient, quick, within};
use crate::vitocal::{Model, Mood, Vitocal, winter, word};
use cave_home_hvac::home::{MostWrites, NotStarted, Open3e, Pace, Table, TableError, What};
use cave_home_mqtt::packet::QoS;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

#[tokio::test]
async fn a_command_that_is_not_carried_out_is_an_error() -> TestResult {
    for mood in [Mood::Stubborn, Mood::Guarded] {
        let mut hub = Hub::empty().await?;
        // One that says that it has not done it need not be waited for.
        let pace = if mood == Mood::Guarded {
            quick()
        } else {
            impatient()
        };
        hub.look_after(vec![Open3e::default().table()], pace)
            .await?;
        let mut model = winter();
        model.mood = mood;
        let pump = Vitocal::connect(hub.address, model).await?;
        hub.until_it_is(HOT_WATER, "47").await?;
        let began = std::time::Instant::now();
        let why = hub
            .refused("number.set_value", HOT_WATER, json!({ "value": 50 }))
            .await?;
        assert!(why.contains("has not done it"), "{why}");
        assert!(began.elapsed() < Duration::from_secs(12));
        assert_eq!(hub.state(HOT_WATER).as_deref(), Some("47"));
        // The next one is not held up by it.
        pump.with(|model| model.mood = Mood::Willing);
        hub.call("number.set_value", HOT_WATER, json!({ "value": 51 }))
            .await?;
        assert_eq!(hub.state(HOT_WATER).as_deref(), Some("51"));
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_bridge_that_loses_its_power_takes_the_heat_pump_with_it() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(HEATING, "auto").await?;
    let mut model = pump.goes().await?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    hub.until_it_is(HEATING, "unavailable").await?;
    // Somebody has turned it at the device meanwhile, and one thing is gone.
    if let Some((_, target)) = model.points.get_mut(&396) {
        *target = json!(44.0);
    }
    model.points.remove(&2488);
    let _pump = Vitocal::connect(hub.address, model).await?;
    hub.until_it_is(HOT_WATER, "44").await?;
    hub.until_it_is(HEATING, "auto").await?;
    let power = "sensor.heat_pump_electricity_use";
    assert_eq!(hub.state(power).as_deref(), Some("unavailable"));
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_that_says_nothing_any_more_is_noticed() -> TestResult {
    tokio::time::pause();
    let hub = Hub::with_open3e().await?;
    // It is there by its own word, and its cable to the heat pump is not.
    hub.says("open3e/LWT", "online").await?;
    hub.says("open3e/DomesticHotWaterTemperatureSetpoint", "47.0")
        .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    let began = tokio::time::Instant::now();
    while hub.state(HOT_WATER).as_deref() != Some("unavailable") {
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(began.elapsed() < Duration::from_secs(20 * 60));
    }
    assert!(began.elapsed() >= Duration::from_secs(14 * 60));
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_is_not_connected_has_no_value() -> TestResult {
    let outside = "sensor.heat_pump_outside_temperature";
    for is_json in [false, true] {
        let hub = Hub::with_open3e().await?;
        let mut model = winter();
        model.is_json = is_json;
        let pump = Vitocal::connect(hub.address, model).await?;
        hub.until_it_is(outside, "-3.5").await?;
        pump.changes(274, "/SensorStatus", word(1, "interruption"));
        hub.until_it_is(outside, "unknown").await?;
        pump.changes(274, "/SensorStatus", word(0, "no_error"));
        hub.until_it_is(outside, "-3.5").await?;
        // No winter is that cold.
        pump.changes(274, "/Actual", json!(-3276.8));
        hub.until_it_is(outside, "unknown").await?;
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn nonsense_is_not_shown() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    let supply = "sensor.heat_pump_supply_temperature";
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(HEATING, "auto").await?;
    hub.until_it_is(supply, "31.4").await?;
    let mut changes = Changes::of(&hub.home);
    // Longer than anything a heat pump says: nobody looks at it.
    let long = format!("51.0{}", " ".repeat(70_000));
    pump.changes(396, "", json!(long));
    pump.changes(268, "", json!("{\"Actual\":"));
    pump.changes(396, "", json!("warm"));
    hub.until_it_is(HOT_WATER, "unknown").await?;
    pump.changes(396, "", json!("NaN"));
    pump.changes(396, "", json!(48.0));
    hub.until_it_is(HOT_WATER, "48").await?;
    assert_eq!(changes.so_far(HOT_WATER), ["unknown", "48"]);
    assert_eq!(hub.state(supply).as_deref(), Some("31.4"));
    // A word that nobody knows yet.
    pump.changes(1415, "/Mode", word(77, "Something new"));
    hub.until_it_is(HEATING, "unknown").await?;
    hub.stop().await
}

#[tokio::test]
async fn faults_are_a_problem_with_their_names() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let mut model = winter();
    model.is_json = true;
    let pump = Vitocal::connect(hub.address, model).await?;
    let fault = "binary_sensor.heat_pump_fault";
    hub.until_it_is(fault, "off").await?;
    pump.with(|model| {
        let list = json!({ "Count": 1, "ListEntries": [
            { "Error": word(9, "InterruptionOutsideSensor"), "DateTime": "2026-01-05 07:12:00" },
        ] });
        model.points.insert(265, ("ErrorDtcList", list));
    });
    pump.changes(265, "/Count", json!(1));
    hub.until_it_is(fault, "on").await?;
    hub.until_it_has(fault, "errors", json!(["InterruptionOutsideSensor"]))
        .await?;
    hub.stop().await
}

/// A Vitocal does not have all data points there are. Each is asked for by
/// itself, and one without an answer is left alone for an hour.
#[tokio::test]
async fn what_the_heat_pump_does_not_have_is_not_asked_for_again_and_again() -> TestResult {
    // With nothing but the clock and the process, half an hour is over soon.
    tokio::time::pause();
    let hub = Hub::empty().await?;
    let mut box_ = hub.server.local_client("open3e").await?;
    box_.subscribe("open3e/cmnd").await?;
    let answers = box_.publisher();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let notes = asked.clone();
    let answering = tokio::spawn(async move {
        while let Some(message) = box_.next().await {
            let request: Value = serde_json::from_slice(&message.payload).unwrap_or_default();
            let number = request["data"][0].as_u64().unwrap_or_default();
            notes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(number);
            let (topic, value) = match number {
                396 => ("open3e/DomesticHotWaterTemperatureSetpoint", "47.0"),
                2369 => ("open3e/HeatPumpCompressorStatistical/hours", "6120.0"),
                _ => continue,
            };
            let _ = answers.publish(topic, value, QoS::AtMostOnce).await;
        }
    });
    let mut hub = hub;
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    asked.lock().unwrap_or_else(PoisonError::into_inner).clear();
    tokio::time::sleep(Duration::from_secs(30 * 60 + 5)).await;
    let count = |number: u64| {
        let asked = asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.iter().filter(|one| **one == number).count()
    };
    // Once a minute what changes all the time, and every ten what is counted.
    assert_eq!(count(396), 30);
    assert_eq!(count(2369), 3);
    // The second circuit.
    assert!(count(1416) <= 3, "{}", count(1416));
    hub.stop().await?;
    within("the end of the answers", answering).await??;
    Ok(())
}

/// `Open3E` can say everything by itself, with `-r` and `-t`. Then it need not be
/// asked.
#[tokio::test]
async fn a_bridge_that_speaks_by_itself_is_not_asked() -> TestResult {
    tokio::time::pause();
    let mut hub = Hub::empty().await?;
    let mut box_ = hub.server.local_client("open3e").await?;
    box_.subscribe("open3e/cmnd").await?;
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    let says = box_.publisher();
    for _ in 0..40 {
        let topic = "open3e/DomesticHotWaterTemperatureSetpoint";
        says.publish(topic, "47.0", QoS::AtMostOnce).await?;
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
    hub.stop().await?;
    let mut asked = 0;
    while let Some(message) = box_.next().await {
        let request: Value = serde_json::from_slice(&message.payload)?;
        asked += u32::from(request["data"][0] == 396);
    }
    // Once, before it had said anything.
    assert!(asked <= 1, "{asked}");
    Ok(())
}

#[tokio::test]
async fn nobody_is_told_that_something_is_done_when_nobody_was_there() -> TestResult {
    let hub = Hub::with_open3e().await?;
    // Values without a bridge that listens to commands.
    hub.says("open3e/DomesticHotWaterTemperatureSetpoint", "47.0")
        .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    let why = hub
        .refused("number.set_value", HOT_WATER, json!({ "value": 50 }))
        .await?;
    assert!(why.contains("does not answer"), "{why}");
    let beyond = hub
        .refused("number.set_value", HOT_WATER, json!({ "value": 80 }))
        .await?;
    assert!(beyond.contains("10 to 60"), "{beyond}");
    hub.stop().await
}

#[tokio::test]
async fn a_table_that_makes_no_sense_is_not_started() -> TestResult {
    let mut hub = Hub::empty().await?;
    let good = Open3e::default().table();
    let mut twice = good.clone();
    twice.values.extend(good.values.first().cloned());
    let mut nameless = good.clone();
    nameless.id = " ".to_owned();
    let mut endless = good.clone();
    for entry in &mut endless.values {
        if let (What::HotWaterTarget, Some(command)) = (entry.value, &mut entry.command) {
            command.max = None;
        }
    }
    let hot_water = "hot_water_target".to_owned();
    for (tables, wrong) in [
        (
            vec![twice],
            TableError::Twice("supply_temperature".to_owned()),
        ),
        (vec![nameless], TableError::NoId),
        (vec![endless], TableError::NoLimits(hot_water)),
        (
            vec![good.clone(), good],
            TableError::TwoWithOneId("open3e".to_owned()),
        ),
    ] {
        let config = hub.config(tables, quick()).await?;
        match cave_home_hvac::home::HeatPumps::start(config, &hub.home).await {
            Err(NotStarted::Table(error)) => assert_eq!(error, wrong),
            Err(other) => return Err(other.into()),
            Ok(_) => return Err(format!("{wrong} was not noticed").into()),
        }
    }
    hub.look_after(Vec::new(), quick()).await?;
    assert_eq!(hub.shown(), Vec::<(String, String)>::new());
    hub.stop().await
}

#[tokio::test]
async fn it_ends_in_every_order() -> TestResult {
    // The home before the adapter.
    let mut hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.home.stop().await?;
    pump.changes(396, "", json!(48.0));
    hub.stop_adapter().await?;
    // The broker before the adapter.
    let mut hub = Hub::with_open3e().await?;
    let _pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.server.stop().await;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    hub.stop_adapter().await?;
    // And the adapter alone: what it has added stays.
    let mut hub = Hub::with_open3e().await?;
    let _pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.stop_adapter().await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("unavailable"));
    assert!(!hub.home.services().has_service("heat_pump", "extra_heat"));
    hub.stop().await
}

/// The program can start it again then.
#[tokio::test]
async fn the_program_hears_that_the_adapter_has_ended() -> TestResult {
    let hub = Hub::with_open3e().await?;
    let _pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    let adapter = hub.adapter.as_ref().ok_or("there is no adapter")?;
    let early = tokio::time::timeout(Duration::from_millis(50), adapter.ended()).await;
    assert!(early.is_err());
    hub.server.stop().await;
    within("the end", adapter.ended()).await?;
    hub.until_it_is(HOT_WATER, "unavailable").await
}

/// The ready table with a question every second.
fn curious() -> Table {
    let mut table = Open3e::default().table();
    for ask in table.values.iter_mut().filter_map(|one| one.ask.as_mut()) {
        ask.every = 1;
    }
    table
}

/// A heat pump that answers for four circuits, of which the house has the first.
fn with_unused_circuits() -> Model {
    let mut model = winter();
    let names = [
        (1416, "MixerTwoCircuitOperationState"),
        (1417, "MixerThreeCircuitOperationState"),
        (1418, "MixerFourCircuitOperationState"),
    ];
    let none = json!({ "Mode": word(255, "Automatic"), "State": word(255, "No request") });
    for (number, name) in names {
        model.points.insert(number, (name, none.clone()));
    }
    let names = [
        (426, "MixerTwoCircuitRoomTemperatureSetpoint"),
        (428, "MixerThreeCircuitRoomTemperatureSetpoint"),
        (430, "MixerFourCircuitRoomTemperatureSetpoint"),
    ];
    for (number, name) in names {
        let rooms = json!({ "Comfort": 22.0, "Standard": 20.0, "Reduced": 18.0 });
        model.points.insert(number, (name, rooms));
    }
    model
}

#[tokio::test]
async fn a_circuit_that_the_house_does_not_have_is_not_shown() -> TestResult {
    let extra = "switch.heat_pump_extra_heat";
    for is_json in [false, true] {
        let hub = Hub::with_open3e().await?;
        let mut model = with_unused_circuits();
        model.is_json = is_json;
        let pump = Vitocal::connect(hub.address, model).await?;
        hub.until_it_is(HEATING, "auto").await?;
        hub.until_it_has(HEATING, "temperature", json!(21.0))
            .await?;
        // The last ones it is asked for.
        hub.until_it_has(HEATING, "heating_curve_shift", json!(2.0))
            .await?;
        pump.changes(428, "/Standard", json!(19.0));
        pump.changes(396, "", json!(48.0));
        hub.until_it_is(HOT_WATER, "48").await?;
        let wish = json!({ "rooms_by": 1, "hot_water": 50 });
        hub.call("heat_pump.extra_heat", extra, wish).await?;
        let written = [json!([[396, 50]]), json!([["424.Standard", 22]])];
        assert_eq!(pump.written(), written);
        // Not even in the list of what the home knows.
        let known = hub.home.entities().list().into_iter();
        let climates = known.filter(|one| one.entity_id.starts_with("climate."));
        assert_eq!(climates.count(), 1);
        // The one that is there stays there when it rests.
        pump.changes(1415, "/State", word(255, "No request"));
        hub.until_it_has(HEATING, "active_program", json!(null))
            .await?;
        assert_eq!(hub.state(HEATING).as_deref(), Some("auto"));
        hub.stop().await?;
    }
    Ok(())
}

/// Another device may have the temperatures of a circuit and not its state.
#[tokio::test]
async fn a_circuit_that_does_not_say_whether_it_is_used_is_shown() -> TestResult {
    let mut hub = Hub::empty().await?;
    hub.look_after(vec![curious()], quick()).await?;
    let mut model = winter();
    model.points.remove(&1415);
    let _pump = Vitocal::connect(hub.address, model).await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn what_the_heat_pump_does_not_say_any_more_is_not_shown_for_ever() -> TestResult {
    let mut hub = Hub::empty().await?;
    hub.look_after(vec![curious()], quick()).await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    let outside = "sensor.heat_pump_outside_temperature";
    hub.until_it_is(outside, "-3.5").await?;
    pump.with(|model| model.points.remove(&274));
    hub.until_it_is(outside, "unavailable").await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("47"));
    hub.stop().await
}

#[tokio::test]
async fn a_broken_sensor_says_nothing_of_its_own() -> TestResult {
    let water = "sensor.heat_pump_hot_water_temperature";
    for is_json in [false, true] {
        let hub = Hub::with_open3e().await?;
        let mut model = winter();
        model.is_json = is_json;
        let room = json!({ "Actual": 20.6, "Error": 0 });
        let name = "MixerOneCircuitRoomTemperatureSensor";
        model.points.insert(334, (name, room));
        let pump = Vitocal::connect(hub.address, model).await?;
        hub.until_it_is(water, "46.2").await?;
        hub.until_it_has(HEATING, "current_temperature", json!(20.6))
            .await?;
        let mut seen = Changes::attribute(&hub.home, HEATING, "current_temperature");
        pump.changes(271, "/SensorStatus", word(1, "interruption"));
        hub.until_it_is(water, "unknown").await?;
        pump.changes(334, "", json!({ "Actual": 0.0, "Error": 1 }));
        // The water of the circuit is what is left.
        hub.until_it_has(HEATING, "current_temperature", json!(30.8))
            .await?;
        // No rule against frost has heard of zero degrees.
        assert!(!seen.values().contains(&json!(0.0)));
        hub.stop().await?;
    }
    Ok(())
}

/// The value every moment, and the word about the sensor only when it changes.
#[tokio::test]
async fn a_value_does_not_wait_for_ever_for_its_sensor() -> TestResult {
    let water = "sensor.heat_pump_hot_water_temperature";
    let hub = Hub::with_open3e().await?;
    let mut last = None;
    for _ in 0..12 {
        hub.says("open3e/DomesticHotWaterSensor/Actual", "46.0")
            .await?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        last = hub.state(water);
    }
    assert_eq!(last.as_deref(), Some("46"));
    hub.stop().await
}

/// The house has it, and the home knows that.
#[tokio::test]
async fn a_circuit_that_rests_when_the_hub_starts_is_still_there() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::with_open3e().await?;
    let pump = Vitocal::connect(hub.address, with_unused_circuits()).await?;
    hub.until_it_is(HEATING, "auto").await?;
    pump.changes(1415, "/State", word(255, "No request"));
    hub.until_it_has(HEATING, "active_program", json!(null))
        .await?;
    hub.stop_adapter().await?;
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(HEATING, "auto").await?;
    pump.changes(1415, "/Mode", word(0, "Off"));
    hub.until_it_is(HEATING, "off").await?;
    let lines = own(&log);
    let about = |circuit: &str| lines.iter().filter(|line| line.contains(circuit)).count();
    // Once each time the adapter starts.
    assert_eq!(about("heating circuit 2"), 2, "{lines:?}");
    assert_eq!(about("heating circuit 1"), 0, "{lines:?}");
    hub.stop().await
}

#[tokio::test]
async fn what_was_silent_for_a_moment_is_asked_again_soon() -> TestResult {
    let mut hub = Hub::empty().await?;
    hub.look_after(vec![curious()], quick()).await?;
    let pump = Vitocal::connect(hub.address, with_unused_circuits()).await?;
    hub.until_it_is(HEATING, "auto").await?;
    let climates = |hub: &Hub| {
        let known = hub.home.entities().list().into_iter();
        known
            .filter(|one| one.entity_id.starts_with("climate."))
            .count()
    };
    let silent = pump.with(|model| {
        let outside = model.points.remove(&274);
        // The one that is there, and one that the house does not have.
        model.points.remove(&1416);
        (outside, model.points.remove(&1415))
    });
    hub.until("a circuit without its state", |hub| {
        hub.state(HEATING).as_deref() != Some("auto")
    })
    .await?;
    let outside = "sensor.heat_pump_outside_temperature";
    hub.until_it_is(outside, "unavailable").await?;
    // Every question had its three tries by now.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(climates(&hub), 1);
    let (Some(outdoors), Some(state)) = silent else {
        return Err("they were not there".into());
    };
    pump.with(|model| {
        model.points.insert(274, outdoors);
        model.points.insert(1415, state);
    });
    hub.until_it_is(HEATING, "auto").await?;
    hub.until_it_is(outside, "-3.5").await?;
    hub.call("climate.turn_off", HEATING, json!({})).await?;
    hub.stop().await
}

/// The bridge has lost the broker for a moment.
#[tokio::test]
async fn a_circuit_without_a_state_does_not_go_when_the_bridge_connects() -> TestResult {
    let mut hub = Hub::empty().await?;
    hub.look_after(vec![curious()], quick()).await?;
    let mut model = winter();
    model.points.remove(&1415);
    let pump = Vitocal::connect(hub.address, model).await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    let mut changes = Changes::of(&hub.home);
    hub.says("open3e/LWT", "online").await?;
    pump.changes(396, "", json!(48.0));
    hub.until_it_is(HOT_WATER, "48").await?;
    assert_eq!(changes.so_far(HEATING), Vec::<String>::new());
    hub.stop().await
}

/// How a heat pump is asked for its outside temperature, which it says, does not
/// say for hours, and says again.
#[tokio::test]
async fn the_pauses_grow_for_a_value_that_is_silent() -> TestResult {
    tokio::time::pause();
    let mut hub = Hub::empty().await?;
    let mut box_ = hub.server.local_client("open3e").await?;
    box_.subscribe("open3e/cmnd").await?;
    let answers = box_.publisher();
    // How often it was asked, and which of the two values it says.
    let state = Arc::new(Mutex::new((0, true, true)));
    let shared = state.clone();
    let answering = tokio::spawn(async move {
        while let Some(message) = box_.next().await {
            let request: Value = serde_json::from_slice(&message.payload).unwrap_or_default();
            let number = request["data"][0].as_u64();
            let (is_outside_there, is_water_there) = {
                let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
                state.0 += u32::from(number == Some(274));
                (state.1, state.2)
            };
            let (topic, value) = match number {
                Some(274) if is_outside_there => ("OutsideTemperatureSensor/Actual", "-3.5"),
                Some(396) if is_water_there => ("DomesticHotWaterTemperatureSetpoint", "47.0"),
                _ => continue,
            };
            let topic = format!("open3e/{topic}");
            let _ = answers.publish(&topic, value, QoS::AtMostOnce).await;
        }
    });
    let set = |outside: bool, water: bool| {
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = (0, outside, water);
    };
    let asked = || state.lock().unwrap_or_else(PoisonError::into_inner).0;
    let minutes = |minutes: u64| tokio::time::sleep(Duration::from_secs(minutes * 60));
    hub.look_after(vec![Open3e::default().table()], Pace::default())
        .await?;
    let outside = "sensor.heat_pump_outside_temperature";
    hub.until_it_is(outside, "-3.5").await?;
    set(true, true);
    minutes(30).await;
    let usually = asked();
    set(false, true);
    minutes(5 * 60).await;
    assert_eq!(hub.state(outside).as_deref(), Some("unavailable"));
    let silent = asked();
    assert!((6..=20).contains(&silent), "{silent}");
    // It is asked as before when it answers.
    set(true, true);
    minutes(61).await;
    assert_eq!(hub.state(outside).as_deref(), Some("-3.5"));
    set(true, true);
    minutes(30).await;
    assert!(asked().abs_diff(usually) <= 1, "{} {usually}", asked());
    // The box is gone as well, and back after a while: then nothing waits for the
    // end of a long pause.
    set(false, true);
    minutes(5 * 60).await;
    assert_eq!(hub.state(outside).as_deref(), Some("unavailable"));
    set(false, false);
    minutes(20).await;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("unavailable"));
    set(true, true);
    minutes(5).await;
    assert_eq!(hub.state(outside).as_deref(), Some("-3.5"));
    hub.stop().await?;
    within("the end of the answers", answering).await??;
    Ok(())
}

/// Whoever reads the log hears of it once, and not each time a rule tries it.
#[tokio::test]
async fn too_many_commands_are_one_line_in_the_log() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::empty().await?;
    let mut config = hub.config(vec![Open3e::default().table()], quick()).await?;
    config.most_writes = MostWrites {
        in_an_hour: 2,
        in_a_day: 100,
    };
    hub.start(config).await?;
    let _pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    for degrees in [48, 49] {
        hub.call("number.set_value", HOT_WATER, json!({ "value": degrees }))
            .await?;
    }
    for degrees in [50, 51, 52] {
        let wish = json!({ "value": degrees });
        let why = hub.refused("number.set_value", HOT_WATER, wish).await?;
        assert!(why.contains("spares its memory until"), "{why}");
        assert!(!why.contains("cannot be reached"), "{why}");
    }
    let lines = own(&log);
    let lines = lines.iter().filter(|line| line.contains("set so often"));
    assert_eq!(lines.count(), 1);
    hub.stop().await
}

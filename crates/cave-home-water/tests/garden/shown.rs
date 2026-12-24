// SPDX-License-Identifier: Apache-2.0
//! What the home has of a garden.

use crate::controller::{Controller, NOW};
use crate::support::{Hub, TestResult, quick, told};
use cave_home_water::opensprinkler::{Language, OpenSprinklerConfig};
use serde_json::json;
use std::sync::atomic::Ordering;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_garden_is_in_the_home_with_its_names() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.until_it_is("switch.garden_watering", "on").await?;
    let expected = [
        ("binary_sensor.garden_paused", "off"),
        ("binary_sensor.garden_rain", "off"),
        ("button.garden_stop_everything", "unknown"),
        ("button.start_program_hedge_only", "unknown"),
        ("button.start_program_morning", "unknown"),
        ("number.beds_duration", "10"),
        ("number.garden_rain_delay", "0"),
        ("number.hedge_duration", "10"),
        ("number.lawn_duration", "10"),
        ("sensor.garden_last_watering", "unknown"),
        ("sensor.garden_running_program", "idle"),
        ("sensor.garden_watering_level", "80"),
        ("switch.garden_watering", "on"),
        ("switch.program_hedge_only", "off"),
        ("switch.program_morning", "on"),
        ("valve.beds", "closed"),
        ("valve.hedge", "closed"),
        ("valve.lawn", "closed"),
        ("valve.pump", "closed"),
    ];
    let expected = expected.map(|(id, state)| (id.to_owned(), state.to_owned()));
    assert_eq!(hub.shown(), expected);

    // A valve for water that is opened and closed. The pump goes on by itself.
    assert_eq!(hub.attribute("valve.lawn", "device_class"), "water");
    assert_eq!(hub.attribute("valve.lawn", "supported_features"), 3);
    assert_eq!(hub.attribute("valve.lawn", "station"), 1);
    assert_eq!(hub.attribute("valve.lawn", "is_closed"), true);
    assert_eq!(hub.attribute("valve.pump", "supported_features"), 0);
    let number = "number.lawn_duration";
    for (name, value) in [
        ("min", json!(1)),
        ("max", json!(1080)),
        ("step", json!(1)),
        ("unit_of_measurement", json!("min")),
        ("device_class", json!("duration")),
    ] {
        assert_eq!(hub.attribute(number, name), value, "{name}");
    }
    assert_eq!(
        hub.attribute("sensor.garden_watering_level", "unit_of_measurement"),
        "%"
    );

    let devices = hub.home.devices().list();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name.as_deref(), Some("Garden"));
    assert_eq!(devices[0].sw_version.as_deref(), Some("2.2.1 (4)"));
    assert_eq!(devices[0].hw_version.as_deref(), Some("3.4"));
    // It is a small computer: one question at a time.
    assert_eq!(garden.at_once.load(Ordering::SeqCst), 1);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_runs_and_its_end_is_seen() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(0, 1, 420);
        garden.queued(1, 1, 300, NOW + 420);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    hub.until_it_has("valve.beds", "waiting", json!(true))
        .await?;
    hub.until_it_is("sensor.garden_running_program", "Morning")
        .await?;
    assert_eq!(hub.attribute("valve.lawn", "minutes_left"), 7);
    assert_eq!(hub.attribute("valve.lawn", "is_closed"), false);
    assert_eq!(hub.attribute("valve.lawn", "started_by"), "Morning");
    assert_eq!(hub.attribute("valve.lawn", "waiting"), false);
    assert_eq!(hub.state("valve.beds").as_deref(), Some("closed"));
    assert_eq!(hub.attribute("valve.beds", "waiting"), true);
    let running = "sensor.garden_running_program";
    assert_eq!(hub.attribute(running, "minutes_left"), 12);
    assert_eq!(hub.attribute(running, "stations"), json!(["Lawn"]));
    let end = hub.attribute(running, "ends_at");
    assert!(
        end.as_str().is_some_and(|end| end.ends_with("+00:00")),
        "{end}"
    );

    garden.change(|garden| garden.later(420));
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.until_it_has("sensor.garden_last_watering", "station", json!("Lawn"))
        .await?;
    assert_eq!(hub.attribute("sensor.garden_last_watering", "minutes"), 7);
    assert_eq!(
        hub.attribute("sensor.garden_last_watering", "started_by"),
        "Morning"
    );
    assert_eq!(
        hub.attribute("sensor.garden_last_watering", "device_class"),
        "timestamp"
    );
    garden.change(|garden| garden.rests(1));
    hub.until_it_is(running, "idle").await?;
    hub.until_it_has("valve.beds", "waiting", json!(false))
        .await?;
    hub.stop().await
}

/// While water runs, the clock of the garden goes on. Nobody needs a new state
/// every few seconds for that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_that_is_known_does_not_change_with_every_look() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(0, 99, 600)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let before = hub.home.states().get("valve.lawn");
    // Its clock and the one of the hub are never quite together.
    garden.change(|garden| garden.later(3));
    let looks = garden.asked("/jc").len();
    while garden.asked("/jc").len() < looks + 5 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(hub.attribute("valve.lawn", "started_by"), "manual");
    let after = hub.home.states().get("valve.lawn");
    assert_eq!(
        before.map(|state| state.last_updated),
        after.map(|state| state.last_updated)
    );
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_household_gives_other_names_in_its_language() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.settings["dname"] = json!("");
    })
    .await?;
    let mut settings = told(&garden)?;
    settings.stations.insert(2, "Rosen".to_owned());
    let scratch = crate::support::Scratch::new()?;
    let config = OpenSprinklerConfig {
        controllers: vec![settings.clone()],
        language: Language::German,
        pace: quick(),
        ..OpenSprinklerConfig::default()
    };
    let hub = Hub::start(config.clone(), scratch)?;
    hub.until_it_is("valve.rosen", "closed").await?;
    hub.until_it_is("switch.programm_morning", "on").await?;
    hub.until_it_is("number.garten_regenpause", "0").await?;
    assert_eq!(hub.state("valve.beds"), None);
    hub.stop().await?;

    settings.name = Some("Hinterhof".to_owned());
    let config = OpenSprinklerConfig {
        controllers: vec![settings],
        language: Language::Turkish,
        ..config
    };
    let hub = Hub::start(config, crate::support::Scratch::new()?)?;
    hub.until_it_is("switch.hinterhof_sulama", "on").await?;
    hub.stop().await
}

/// A rule names a programme. When another one gets its place in the list, the
/// rule does not water something else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_is_known_by_its_name_and_not_by_its_place() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("switch.program_morning", "on").await?;
    garden.change(|garden| {
        garden.programs.remove(0);
    });
    hub.until("the first one is gone", |hub| {
        hub.state("switch.program_morning").is_none()
            && hub.state("button.start_program_morning").is_none()
    })
    .await?;
    assert_eq!(
        hub.state("switch.program_hedge_only").as_deref(),
        Some("off")
    );
    hub.call("switch.turn_on", "switch.program_hedge_only", json!({}))
        .await?;
    assert_eq!(garden.asked("/cp"), ["/cp?pid=0&en=1"]);
    hub.until_it_is("switch.program_hedge_only", "on").await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_boards_and_two_pumps() -> TestResult {
    let garden = Controller::with(|garden| {
        let names: Vec<String> = (1..=24).map(|number| format!("Bed {number}")).collect();
        garden.options["mas2"] = json!(24);
        garden.stations["snames"] = json!(names);
        garden.stations["stn_dis"] = json!([0, 0, 0b0000_0001]);
        garden.settings["nbrd"] = json!(3);
        garden.settings["sbits"] = json!([0, 0, 0, 0]);
        garden.settings["ps"] = crate::controller::idle(24);
        garden.runs(9, 2, 60);
        garden.runs(22, 254, 60);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.bed_10", "open").await?;
    hub.until_it_is("valve.bed_23", "open").await?;
    assert_eq!(hub.attribute("valve.bed_23", "started_by"), "once");
    let open = hub.shown().into_iter().filter(|(_, state)| state == "open");
    assert_eq!(open.count(), 2);
    for pump in ["valve.bed_8", "valve.bed_24"] {
        assert_eq!(hub.attribute(pump, "supported_features"), 0);
    }
    assert_eq!(hub.state("valve.bed_17"), None);
    hub.stop().await
}

/// A station that is switched off in the controller for the winter comes back
/// with everything the household has made of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_is_switched_off_is_not_forgotten() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    garden.change(|garden| garden.stations["stn_dis"] = json!([0b0111_1001]));
    hub.until_it_is("valve.lawn", "unavailable").await?;
    garden.change(|garden| garden.stations["stn_dis"] = json!([0b0111_1000]));
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_controllers_are_two_and_one_with_two_addresses_is_one() -> TestResult {
    let front = Controller::new().await?;
    let back = Controller::with(|garden| {
        garden.settings["mac"] = json!("00:00:5E:00:53:02");
        garden.settings["dname"] = json!("Back");
        garden.stations["snames"][0] = json!("Orchard");
    })
    .await?;
    let same = Controller::new().await?;
    let settings = vec![told(&front)?, told(&back)?];
    let hub = Hub::set_up(settings, quick())?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.until_it_is("valve.orchard", "closed").await?;
    hub.stop().await?;

    // Which one of the two addresses is the garden, is for the faster to say.
    let hub = Hub::set_up(vec![told(&front)?, told(&same)?], quick())?;
    hub.until("a lawn", |hub| hub.state("valve.lawn").is_some())
        .await?;
    crate::support::within("the one that is there twice", async {
        while !hub.adapter.as_ref().is_some_and(|adapter| {
            let twice = Some(cave_home_water::opensprinkler::Trouble::Twice);
            adapter.controllers().iter().any(|one| one.trouble == twice)
        }) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await?;
    let lawns = hub
        .shown()
        .into_iter()
        .filter(|(id, _)| id.starts_with("valve.lawn"));
    assert_eq!(lawns.count(), 1);
    hub.stop().await
}

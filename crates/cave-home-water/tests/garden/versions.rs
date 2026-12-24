// SPDX-License-Identifier: Apache-2.0
//! Older controllers and newer ones.

use crate::controller::Controller;
use crate::support::{Hub, TestResult};
use cave_home_water::opensprinkler::Trouble;
use serde_json::json;

/// Before 2.2.0 there are no groups in the queue and no pause. This one does not
/// say its hardware address either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_controller_has_less_and_works() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.options = json!({ "fwv": 219, "hwv": 23, "mas": 0, "sn1t": 1, "wl": 100 });
        garden.stations = json!({ "snames": ["Lawn", "Beds"], "stn_dis": [0] });
        garden.programs = vec![json!([1, 127, 0, [360, 0, 0, 0], [600, 0], "Early"])];
        garden.settings = json!({
            "devt": 1_797_000_000, "nbrd": 1, "en": 1, "sn1": 1, "rd": 0, "rdst": 0,
            "sbits": [1, 0], "ps": [[1, 90, 1_797_000_000], [0, 0, 0]], "lrun": [0, 0, 0, 0],
        });
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    hub.until_it_is("sensor.garden_running_program", "Early")
        .await?;
    assert_eq!(hub.attribute("valve.lawn", "minutes_left"), 2);
    assert_eq!(
        hub.state("binary_sensor.garden_rain").as_deref(),
        Some("on")
    );
    assert_eq!(hub.state("binary_sensor.garden_paused"), None);
    let whole = "switch.garden_watering";
    let why = hub
        .refused("opensprinkler.pause", whole, json!({ "minutes": 5 }))
        .await?;
    assert!(why.contains("cannot do that"), "{why}");
    hub.call("valve.open_valve", "valve.beds", json!({}))
        .await?;
    hub.until_it_is("valve.beds", "open").await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_controller_may_say_more() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.options["fwm"] = json!(7);
        garden.options["hwv"] = json!(40);
        garden.options["mas3"] = json!(3);
        garden.options["sn3t"] = json!(1);
        garden.options["sn4t"] = json!(240);
        garden.settings["sn3"] = json!(1);
        garden.settings["sn4"] = json!(0);
        garden.settings["cs"] = json!([[0, 1, 2, 60, 60, 0, 0, 1]]);
        garden.settings["bap"] = json!([0]);
        garden.programs[0]
            .as_array_mut()
            .into_iter()
            .for_each(|program| program.push(json!({ "flag": 1, "uuid": 5 })));
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("switch.program_morning", "on").await?;
    assert_eq!(hub.attribute("valve.hedge", "supported_features"), 0);
    // The first of its kind has the name, and the others a number.
    assert_eq!(
        hub.state("binary_sensor.garden_rain").as_deref(),
        Some("off")
    );
    assert_eq!(
        hub.state("binary_sensor.garden_rain_3").as_deref(),
        Some("on")
    );
    assert_eq!(
        hub.state("binary_sensor.garden_switch").as_deref(),
        Some("off")
    );
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_is_too_old_is_told_apart() -> TestResult {
    let garden = Controller::with(|garden| garden.options["fwv"] = json!(218)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_has_trouble(Trouble::TooOld).await?;
    assert_eq!(hub.shown(), []);
    // Somebody has updated it.
    garden.change(|garden| garden.options["fwv"] = json!(221));
    hub.until_it_is("valve.lawn", "closed").await?;
    assert_eq!(hub.trouble(), None);
    hub.stop().await
}

/// A pause can be set and ended since 2.2.1(1). Before that there is only one that
/// is switched, and nobody knows which way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_is_shown_before_it_can_be_set() -> TestResult {
    let whole = "switch.garden_watering";
    for (firmware, minor, can) in [(220, 9, false), (221, 0, false), (221, 1, true)] {
        let garden = Controller::with(|garden| {
            garden.options["fwv"] = json!(firmware);
            garden.options["fwm"] = json!(minor);
        })
        .await?;
        let hub = Hub::with(&garden)?;
        hub.until_it_is("binary_sensor.garden_paused", "off")
            .await?;
        let pause = hub
            .call("opensprinkler.pause", whole, json!({ "minutes": 5 }))
            .await;
        assert_eq!(pause.is_ok(), can, "{firmware} {minor}: {pause:?}");
        assert_eq!(garden.asked("/pq").is_empty(), !can);
        hub.stop().await?;
    }
    Ok(())
}

/// Numbers that no garden has end nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_strange_number_ends_nothing() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.queued(0, 1, i64::MAX, i64::MAX);
        garden.settings["devt"] = json!(-5);
        garden.settings["rd"] = json!(1);
        garden.settings["rdst"] = json!(i64::MAX);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_has("valve.lawn", "waiting", json!(true))
        .await?;
    garden.change(|garden| {
        garden.rests(0);
        garden.settings["rd"] = json!(0);
    });
    hub.until_it_has("valve.lawn", "waiting", json!(false))
        .await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn there_are_as_many_programs_as_a_controller_has() -> TestResult {
    let list = |count: usize| {
        let programs = (1..=count).map(|n| json!([1, 0, 0, [0], [0], format!("P{n}")]));
        programs.collect::<Vec<_>>()
    };
    let garden = Controller::with(|garden| garden.programs = list(40)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("switch.program_p40", "on").await?;
    garden.change(|garden| garden.programs = list(101));
    hub.until_it_has_trouble(Trouble::Strange).await?;
    assert_eq!(hub.state("switch.program_p41"), None);
    hub.stop().await
}

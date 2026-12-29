// SPDX-License-Identifier: Apache-2.0
//! Rain, soil, and the water that has run.

use crate::controller::Controller;
use crate::support::{Hub, TestResult, quick, told};
use cave_home_water::opensprinkler::VolumeUnit;
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rain_and_soil_are_wet_or_dry() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.options["sn2t"] = json!(3);
        garden.settings["sn2"] = json!(1);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("binary_sensor.garden_rain", "off").await?;
    hub.until_it_is("binary_sensor.garden_soil", "on").await?;
    for id in ["binary_sensor.garden_rain", "binary_sensor.garden_soil"] {
        assert_eq!(hub.attribute(id, "device_class"), "moisture");
        // A garden may be wet.
        assert_eq!(hub.attribute(id, "danger"), false);
    }
    garden.change(|garden| garden.settings["sn1"] = json!(1));
    hub.until_it_is("binary_sensor.garden_rain", "on").await?;
    // Without a meter there is none in the home.
    assert_eq!(hub.state("sensor.garden_water_flow"), None);
    assert_eq!(hub.state("sensor.garden_water_used_today"), None);
    assert_eq!(garden.asked("/jl"), [""; 0]);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_meter_shows_the_flow_and_what_has_run_today() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.options["sn1t"] = json!(2);
        // 2.5 for each turn of the meter: 250 = 0 * 256 + 250.
        garden.options["fpr0"] = json!(250);
        garden.settings["flcrt"] = json!(6);
        // Two programmes have ended today, with 40 and 12 turns.
        garden.log = json!([
            [40, "fl", 600, 1_796_990_000],
            [1, 0, 600, 1_796_990_000, 4.0],
            [12, "fl", 300, 1_796_995_000],
            [0, "rd", 86400, 1_796_996_000]
        ]);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    // 6 turns in 30 seconds are 12 in a minute.
    hub.until_it_is("sensor.garden_water_flow", "30").await?;
    hub.until_it_is("sensor.garden_water_used_today", "130")
        .await?;
    assert_eq!(garden.asked("/jl")[0], "/jl?hist=0&type=fl");
    let flow = |name: &str| hub.attribute("sensor.garden_water_flow", name);
    assert_eq!(flow("device_class"), "volume_flow_rate");
    assert_eq!(flow("unit_of_measurement"), "L/min");
    assert_eq!(flow("state_class"), "measurement");
    let used = |name: &str| hub.attribute("sensor.garden_water_used_today", name);
    assert_eq!(used("device_class"), "water");
    assert_eq!(used("unit_of_measurement"), "L");
    assert_eq!(used("state_class"), "total_increasing");
    assert_eq!(hub.state("binary_sensor.garden_rain"), None);

    // Midnight.
    garden.change(|garden| garden.log = json!([]));
    hub.until_it_is("sensor.garden_water_used_today", "0")
        .await?;
    // A log that nobody understands says nothing, and is no reason for the
    // rest of the garden to be away.
    garden.change(|garden| garden.log = json!({ "result": 32 }));
    hub.until_it_is("sensor.garden_water_used_today", "unknown")
        .await?;
    assert_eq!(hub.state("valve.lawn").as_deref(), Some("closed"));
    hub.stop().await?;

    let mut settings = told(&garden)?;
    settings.volume = VolumeUnit::Gallons;
    let hub = Hub::set_up(vec![settings], quick())?;
    hub.until_it_has(
        "sensor.garden_water_flow",
        "unit_of_measurement",
        json!("gal/min"),
    )
    .await?;
    hub.stop().await
}

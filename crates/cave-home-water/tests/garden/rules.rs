// SPDX-License-Identifier: Apache-2.0
//! The rules in `docs/devices/opensprinkler.md` do what the page says: water at
//! sunrise unless it rains, a stop in the rain, and a valve that closes when
//! water is where it should not be. They are rules like all others: the sensor on
//! the floor is of another family, and this crate knows nothing about it.

use crate::controller::Controller;
use crate::support::{Hub, Scratch, TestError, TestResult, quick, told, until_asked, within};
use cave_home_automation::place::Place;
use cave_home_automation::rules;
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError, NewEntity, TestClock};
use cave_home_water::opensprinkler::OpenSprinklerConfig;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// The rules of the example on the page that has `name` in it.
fn of_the_page(name: &str) -> Result<String, TestError> {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/devices/opensprinkler.md");
    let page = std::fs::read_to_string(page)?;
    let examples = page.split("```yaml\n").skip(1);
    let mut examples = examples.filter_map(|rest| rest.split("```\n").next());
    let example = examples.find(|example| example.contains(name));
    let (_, rules) = example
        .and_then(|example| example.split_once("automation:\n"))
        .ok_or("the page has no such rule")?;
    let rules = rules
        .lines()
        .map(|line| line.strip_prefix("  ").unwrap_or(line));
    Ok(rules.collect::<Vec<_>>().join("\n"))
}

fn follow(hub: &Hub, name: &str) -> TestResult {
    let text = of_the_page(name)?;
    let file = rules::from_text(&text).map_err(|problems| format!("{problems:?}"))?;
    assert!(!file.rules.is_empty());
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    Ok(())
}

/// Something of another family.
fn other(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "zigbee".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lawn_is_watered_at_sunrise_unless_it_has_rained() -> TestResult {
    let garden = Controller::new().await?;
    let hands = TestClock::at(datetime!(2027-06-01 04:00 +2));
    let clock = hands.clock().in_zone("Europe/Vienna")?;
    clock.set_place(Some(Place::new(48.21, 16.37, 0.0)?));
    let config = OpenSprinklerConfig {
        controllers: vec![told(&garden)?],
        pace: quick(),
        ..OpenSprinklerConfig::default()
    };
    let hub = Hub::start_with(clock, config, Scratch::new()?)?;
    hub.until_it_is("binary_sensor.garden_rain", "off").await?;
    follow(&hub, "Water the lawn")?;
    assert_eq!(garden.asked("/cm"), [""; 0]);
    // The sun rises a few minutes before five.
    hands.pass(Duration::from_secs(2 * 3600));
    until_asked(&garden, "/cm").await?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=1&t=900"]);
    hub.until_it_is("valve.lawn", "open").await?;

    garden.change(|garden| garden.settings["sn1"] = json!(1));
    until_asked(&garden, "/cv?rd=24").await?;
    assert_eq!(garden.asked("/cv"), ["/cv?rsn=1", "/cv?rd=24"]);
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.until_it_is("number.garden_rain_delay", "24").await?;
    // The next morning is dry again, and the ground is still wet.
    garden.change(|garden| garden.settings["sn1"] = json!(0));
    hub.until_it_is("binary_sensor.garden_rain", "off").await?;
    let mut runs = unbounded_channel();
    let said = runs.0.clone();
    let _listening = hub.home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &cave_home_hub::Event| {
            let _ = said.send(event.data.to_string());
        }),
    );
    hands.pass(Duration::from_secs(24 * 3600));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(runs.1.try_recv().is_err());
    // And the one after that is for watering.
    garden.change(|garden| garden.later(25 * 3600));
    hub.until_it_is("number.garden_rain_delay", "0").await?;
    hands.pass(Duration::from_secs(24 * 3600));
    within("the water", async {
        while garden.asked("/cm").len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wet_floor_closes_the_valve() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(0, 99, 600)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let floor = hub
        .home
        .add(other("binary_sensor", "Laundry floor"), None)?;
    let looks = || Attributes::from([("device_class".to_owned(), json!("moisture"))]);
    floor.report("off", looks())?;
    follow(&hub, "Water on the floor")?;
    floor.report("on", looks())?;
    until_asked(&garden, "/cm?sid=0&en=0").await?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// The tap for the whole house, of another family.
struct Tap(UnboundedSender<Command>);

impl Control for Tap {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move { noted.map_err(|_| ControlError::NotSupported) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn water_that_runs_while_nothing_is_open_closes_the_tap() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.options["sn1t"] = json!(2);
        garden.settings["flcrt"] = json!(5);
        garden.runs(0, 99, 600);
    })
    .await?;
    let hands = TestClock::at(datetime!(2027-06-01 12:00 +2));
    let config = OpenSprinklerConfig {
        controllers: vec![told(&garden)?],
        pace: quick(),
        ..OpenSprinklerConfig::default()
    };
    let hub = Hub::start_with(hands.clock(), config, Scratch::new()?)?;
    hub.until_it_is("sensor.garden_water_flow", "10").await?;
    let (sender, mut asked) = unbounded_channel();
    let tap = other("switch", "Main tap");
    let tap = hub.home.add(tap, Some(Arc::new(Tap(sender))))?;
    tap.report("on", Attributes::new())?;
    follow(&hub, "nothing is open")?;

    // The lawn is watered: that is what the water is for.
    let flows = |garden: &Controller, turns: i64| {
        garden.change(|garden| garden.settings["flcrt"] = json!(turns));
    };
    flows(&garden, 0);
    hub.until_it_is("sensor.garden_water_flow", "0").await?;
    flows(&garden, 5);
    hub.until_it_is("sensor.garden_water_flow", "10").await?;
    hands.pass(Duration::from_secs(301));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(asked.try_recv().is_err());

    garden.change(|garden| garden.rests(0));
    hub.until_it_is("sensor.garden_running_program", "idle")
        .await?;
    flows(&garden, 0);
    hub.until_it_is("sensor.garden_water_flow", "0").await?;
    flows(&garden, 1);
    hub.until_it_is("sensor.garden_water_flow", "2").await?;
    hands.pass(Duration::from_secs(301));
    let command = within("the tap", asked.recv()).await?;
    assert_eq!(command, Some(Command::OFF));

    // A valve that does not close after its time: the water never stops in
    // between.
    garden.change(|garden| garden.runs(0, 99, 600));
    hub.until_it_is("sensor.garden_running_program", "manual")
        .await?;
    garden.change(|garden| garden.rests(0));
    hub.until_it_is("sensor.garden_running_program", "idle")
        .await?;
    hands.pass(Duration::from_secs(301));
    let command = within("the tap", asked.recv()).await?;
    assert_eq!(command, Some(Command::OFF));
    hub.stop().await
}

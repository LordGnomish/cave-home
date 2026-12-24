// SPDX-License-Identifier: Apache-2.0
//! Days in time-lapse: the test holds the clock of the home.

use crate::device::Device;
use crate::roof::{
    BASE, Chain, RUNNING, SLEEPING, at_pace, berlin, home, inverter, look_after, place, roof,
};
use cave_home_automation::rules;
use cave_home_energy::testing::{Log, TestHome, TestResult, quick, within};
use cave_home_energy::{Energy, EnergyConfig, Flow, Grid, Pace, Roof};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, NewEntity};
use cave_home_solar_sunspec::home::{SunSpec, SunSpecConfig};
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

const fn hours(count: u64) -> Duration {
    Duration::from_secs(count * 3600)
}

const POWER: &str = "sensor.roof_8_ac_power";
const STATUS: &str = "sensor.roof_8_status";
const ENERGY: &str = "sensor.roof_8_total_energy";

/// The inverter has no power at night. That is no error; at noon it is one.
#[tokio::test]
async fn an_inverter_sleeps_and_gets_up_and_disappears_at_noon() -> TestResult {
    let log = Log::listen();
    let mut device = Device::plug_in().await?;
    device.put(1, BASE, &roof(5000, 10_000, RUNNING, [0, 1000, 1000]));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(POWER, "5000").await?;

    // Half past nine in the evening, and the last thing it says is 3 W.
    home.clock.pass(hours(8) + hours(1) / 2);
    device.put(1, BASE, &roof(3, 42_000, RUNNING, [300, 1000, 9000]));
    home.until_it_is(POWER, "3").await?;
    home.clock.pass(hours(1) / 2);
    device.unplug().await;
    home.until_it_is(STATUS, "sleeping").await?;
    home.until_they_are(&[
        (POWER, "0"),
        (ENERGY, "42"),
        ("sensor.roof_8_ac_voltage", "unknown"),
        ("binary_sensor.roof_8_problem", "off"),
        // Nobody knows what goes through the meter meanwhile.
        ("sensor.meter_power", "unavailable"),
    ])
    .await?;
    // It stays like this, however often it is asked.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(home.state(POWER).as_deref(), Some("0"));
    let of_meter = home.state("sensor.meter_power");
    assert_eq!(of_meter.as_deref(), Some("unavailable"));
    // What it has never said is not there at night either.
    assert_eq!(home.state("sensor.roof_8_dc_power"), None);

    // Twenty past five: the sun is up, and the inverter is not yet.
    home.clock.pass(hours(7) + hours(1) / 3);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(home.state(STATUS).as_deref(), Some("sleeping"));
    home.clock.pass(hours(1) + hours(2) / 3);
    device.put(1, BASE, &roof(120, 42_010, RUNNING, [100, 1100, 9000]));
    device.plug_in_again().await?;
    home.until_they_are(&[(POWER, "120"), ("sensor.meter_power", "100")])
        .await?;
    let of_meter = "Meter at";
    let lines = log.lines();
    assert!(
        lines.iter().all(|line| line.starts_with(of_meter)),
        "{lines:?}"
    );

    home.clock.pass(hours(6));
    device.unplug().await;
    home.until_they_are(&[(POWER, "unavailable"), (ENERGY, "unavailable")])
        .await?;
    let said = format!(
        "Roof 8 at {} does not answer — check that it has power",
        device.address
    );
    within("a line in the log", async {
        while !log.lines().contains(&said) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let times = log.lines().iter().filter(|line| **line == said).count();
    assert_eq!(times, 1);
    device.plug_in_again().await?;
    home.until_it_is(POWER, "120").await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let back = format!("Roof 8 at {} answers now", device.address);
    let times = log.lines().iter().filter(|line| **line == back).count();
    assert_eq!(times, 1);
    adapter.stop().await;
    home.stop().await
}

/// Some answer all night, and say 0 for what they have made.
#[tokio::test]
async fn a_total_of_0_is_none() -> TestResult {
    let newer = |power: u16, energy: u16| {
        let mut values = vec![0xFFFF; 153];
        for (at, value) in [(0, 1), (2, 3), (4, 0), (5, 0), (8, power)] {
            values[at] = value;
        }
        values[17..21].copy_from_slice(&[0, 0, 0, energy]);
        values[113..121].fill(0);
        Chain::new()
            .who("Sunmaker", "Roof 9", "R-9000")
            .model(701, &values)
            .end()
    };
    let device = Device::plug_in().await?;
    device.put(1, BASE, &newer(70, 0));
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    let (power, energy) = ("sensor.roof_9_ac_power", "sensor.roof_9_total_energy");
    home.until_it_is(power, "70").await?;
    assert_eq!(home.state(energy), None);
    device.put(1, BASE, &newer(80, 42_000));
    home.until_it_is(energy, "42").await?;
    device.put(1, BASE, &newer(0, 0));
    home.until_it_is(power, "0").await?;
    assert_eq!(home.state(energy).as_deref(), Some("42"));
    adapter.stop().await;
    home.stop().await
}

/// Nobody has said where the house is.
#[tokio::test]
async fn an_inverter_that_has_said_good_night_is_not_missed() -> TestResult {
    let mut device = Device::plug_in().await?;
    device.put(1, BASE, &roof(0, 42_000, SLEEPING, [300, 1000, 9000]));
    let home = home()?;
    let config = SunSpecConfig {
        places: vec![place(&device, &[1])?],
        ..SunSpecConfig::default()
    };
    let adapter = SunSpec::start(config, &home.home)?;
    home.until_it_is(STATUS, "sleeping").await?;
    device.unplug().await;
    home.until_it_is("sensor.roof_8_ac_voltage", "unknown")
        .await?;
    home.until_they_are(&[(POWER, "0"), (ENERGY, "42")]).await?;
    // It sleeps for longer than any night.
    home.clock.pass(hours(25));
    home.until_it_is(POWER, "unavailable").await?;
    adapter.stop().await;
    home.stop().await
}

/// The panels give nothing at night. What the battery does in the meantime
/// nobody knows, and nobody says that it is 0.
#[tokio::test]
async fn a_battery_does_not_sleep_with_its_inverter() -> TestResult {
    let mut battery = vec![0xFFFF; 24];
    battery[6] = 80;
    battery[9] = 3;
    battery[20] = 0;
    let chain = Chain::new()
        .who("Sunmaker", "Hybrid", "H-1")
        .model(103, &inverter(0, 42_000, SLEEPING))
        .model(124, &battery)
        .end();
    let mut device = Device::plug_in().await?;
    device.put(1, BASE, &chain);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    let charge = "sensor.hybrid_state_of_charge";
    home.until_it_is(charge, "80").await?;
    // Ten in the evening.
    home.clock.pass(hours(9));
    device.unplug().await;
    home.until_it_is(charge, "unavailable").await?;
    home.until_they_are(&[
        ("sensor.hybrid_battery_status", "unavailable"),
        ("sensor.hybrid_ac_power", "0"),
        ("sensor.hybrid_total_energy", "42"),
    ])
    .await?;
    adapter.stop().await;
    home.stop().await
}

/// Good night is a word, or no power any more. An inverter that has said
/// neither is missed.
#[tokio::test]
async fn what_counts_as_good_night() -> TestResult {
    for (power, state, after) in [
        (0, RUNNING, "0"),
        (3, SLEEPING, "0"),
        (3, RUNNING, "unavailable"),
    ] {
        let mut device = Device::plug_in().await?;
        device.put(1, BASE, &roof(power, 42_000, state, [300, 1000, 9000]));
        let home = home()?;
        let config = SunSpecConfig {
            places: vec![place(&device, &[1])?],
            ..SunSpecConfig::default()
        };
        let adapter = SunSpec::start(config, &home.home)?;
        home.until_it_is("sensor.meter_power", "300").await?;
        device.unplug().await;
        // The meter is gone for certain, and is asked after the inverter.
        home.until_it_is("sensor.meter_power", "unavailable")
            .await?;
        home.until_it_is(POWER, after).await?;
        adapter.stop().await;
        home.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_inverter_that_is_not_there_yet_at_night_is_no_error() -> TestResult {
    let log = Log::listen();
    let mut device = Device::plug_in().await?;
    device.unplug().await;
    device.put(1, BASE, &roof(900, 42_000, RUNNING, [300, 1000, 9000]));
    let home = TestHome::at(datetime!(2021-06-21 23:30 +2), "Europe/Berlin")?;
    assert!(berlin()?.is_some());
    let pace = Pace {
        longest_pause: Duration::from_millis(10),
        ..quick()
    };
    let adapter = at_pace(&home, vec![place(&device, &[1])?], pace)?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(log.lines(), [""; 0]);
    home.clock.pass(hours(9));
    within("a line in the log", async {
        while log.lines().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert!(log.lines()[0].contains("does not answer"));
    assert!(log.lines()[0].contains("`units`"));
    device.plug_in_again().await?;
    home.until_it_is(POWER, "900").await?;
    let back = format!("the inverter at {}, device 1, answers now", device.address);
    assert_eq!(log.lines()[1..], [back]);
    adapter.stop().await;
    home.stop().await
}

/// A switch that notes what it is asked for.
struct Machine(UnboundedSender<Command>);

impl Control for Machine {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move { noted.map_err(|_| ControlError::NotSupported) })
    }
}

const RULE: &str = r#"
- alias: "The washing machine runs on sun"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.solar_power_to_spare
      above: 1500
      for:
        minutes: 10
  actions:
    - action: switch.turn_on
      target:
        entity_id: switch.washing_machine
"#;

/// From the registers of the inverter to the washing machine, on a day with
/// clouds, and what the day has brought.
#[tokio::test]
async fn a_sunny_day_with_a_cloud_starts_the_washing_machine() -> TestResult {
    let device = Device::plug_in().await?;
    let home = TestHome::at(datetime!(2021-06-21 06:00 +2), "Europe/Berlin")?;
    let (sender, mut asked) = unbounded_channel();
    let machine = NewEntity {
        platform: "test".to_owned(),
        unique_id: "machine".to_owned(),
        domain: "switch".to_owned(),
        name: "Washing machine".to_owned(),
        device: None,
    };
    home.home
        .add_entity(machine, Some(Arc::new(Machine(sender))))?;
    let file = rules::from_text(RULE).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.home.automations().add(rule.config)?;
    }
    device.put(1, BASE, &roof(50, 100_000, RUNNING, [350, 20_000, 30_000]));
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    let config = EnergyConfig {
        grid: Some(Grid {
            power: Flow {
                entity: "sensor.meter_power".to_owned(),
                inverted: false,
            },
            taken: Some("sensor.meter_energy_consumed".to_owned()),
            given: Some("sensor.meter_energy_produced".to_owned()),
        }),
        roofs: vec![Roof {
            power: POWER.to_owned(),
            energy: Some(ENERGY.to_owned()),
        }],
        // Longer than the adapter needs to show the inverter and the meter.
        settle: Duration::from_millis(20),
        look: Duration::from_millis(50),
        ..EnergyConfig::default()
    };
    let energy = Energy::start(config, &home.home)?;
    home.until_they_are(&[
        ("sensor.rest_of_the_home_power", "400"),
        ("sensor.solar_energy_today", "0"),
    ])
    .await?;

    let spare = "sensor.solar_power_to_spare";
    home.clock.pass(hours(4));
    device.put(
        1,
        BASE,
        &roof(2600, 104_000, RUNNING, [-2200, 20_100, 33_000]),
    );
    home.until_it_is(spare, "2200").await?;
    home.clock.pass(Duration::from_secs(7 * 60));
    // A cloud.
    device.put(
        1,
        BASE,
        &roof(700, 104_200, RUNNING, [-300, 20_100, 33_100]),
    );
    home.until_it_is(spare, "300").await?;
    home.clock.pass(Duration::from_secs(20 * 60));
    device.put(
        1,
        BASE,
        &roof(2700, 104_500, RUNNING, [-2300, 20_100, 33_200]),
    );
    home.until_it_is(spare, "2300").await?;
    home.clock.pass(Duration::from_secs(8 * 60));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(asked.try_recv().is_err(), "it was eight minutes");
    home.clock.pass(Duration::from_secs(3 * 60));
    let command = within("the washing machine", asked.recv()).await?;
    assert_eq!(command, Some(Command::ON));

    home.clock.pass(hours(11));
    device.put(1, BASE, &roof(0, 125_000, SLEEPING, [400, 21_000, 45_000]));
    home.until_they_are(&[
        ("sensor.solar_energy_today", "25"),
        ("sensor.energy_from_the_grid_today", "1"),
        ("sensor.energy_to_the_grid_today", "15"),
        ("sensor.rest_of_the_home_today", "11"),
    ])
    .await?;
    energy.stop().await;
    adapter.stop().await;
    home.stop().await
}

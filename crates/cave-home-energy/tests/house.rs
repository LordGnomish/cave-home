// SPDX-License-Identifier: Apache-2.0
//! The balance of a house in the running home. The sensors are the test, and
//! so is the clock.

use cave_home_automation::rules;
use cave_home_energy::testing::{Log, TestError, TestHome, TestResult, within};
use cave_home_energy::{Battery, Car, Energy, EnergyConfig, EnergyError, Flow, Grid, Lang, Roof};
use cave_home_hub::{Command, Control, ControlError, NewEntity};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

const fn minutes(count: u64) -> Duration {
    Duration::from_secs(count * 60)
}

fn flow(entity: &str) -> Flow {
    Flow {
        entity: entity.to_owned(),
        inverted: false,
    }
}

/// A house with a roof, a battery next to it, a car and a meter.
fn config(home: &TestHome) -> EnergyConfig {
    EnergyConfig {
        grid: Some(Grid {
            power: flow("sensor.meter"),
            taken: Some("sensor.meter_in".to_owned()),
            given: Some("sensor.meter_out".to_owned()),
        }),
        roofs: vec![Roof {
            power: "sensor.roof".to_owned(),
            energy: Some("sensor.roof_total".to_owned()),
        }],
        batteries: vec![Battery {
            power: flow("sensor.battery"),
            given: Some("sensor.battery_out".to_owned()),
            taken: Some("sensor.battery_in".to_owned()),
            behind: None,
        }],
        cars: vec![Car {
            power: "sensor.garage".to_owned(),
            energy: Some("sensor.garage_total".to_owned()),
        }],
        file: Some(home.scratch.path().join("energy.json")),
        settle: Duration::from_millis(2),
        look: Duration::from_millis(20),
        ..EnergyConfig::default()
    }
}

const SENSORS: [(&str, &str); 9] = [
    ("Meter", "W"),
    ("Meter in", "kWh"),
    ("Meter out", "kWh"),
    ("Roof", "W"),
    ("Roof total", "Wh"),
    ("Battery", "W"),
    ("Battery out", "kWh"),
    ("Battery in", "kWh"),
    ("Garage", "kW"),
];

/// A home with the sensors of that house, and what they say.
fn home_at(start: OffsetDateTime) -> Result<TestHome, TestError> {
    let home = TestHome::at(start, "Europe/Berlin")?;
    sensors(&home)?;
    Ok(home)
}

fn sensors(home: &TestHome) -> TestResult {
    for (name, _) in SENSORS {
        home.sensor(name)?;
    }
    home.sensor("Garage total")?;
    home.says("sensor.garage_total", "7100", "kWh")
}

fn say(home: &TestHome, values: [&str; 9]) -> TestResult {
    for ((name, unit), value) in SENSORS.into_iter().zip(values) {
        let id = format!("sensor.{}", name.to_lowercase().replace(' ', "_"));
        home.says(&id, value, unit)?;
    }
    Ok(())
}

const NOON: [&str; 9] = [
    "-500", "1000", "2000", "4000", "9000000", "-1000", "300", "320", "1.8",
];

#[tokio::test]
async fn a_house_at_noon() -> TestResult {
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let energy = Energy::start(config(&home), &home.home)?;
    home.until_they_are(&[
        ("sensor.grid_power", "-500"),
        ("sensor.solar_power", "4000"),
        ("sensor.battery_power", "-1000"),
        ("sensor.car_charging_power", "1800"),
        ("sensor.rest_of_the_home_power", "700"),
        ("sensor.solar_power_to_spare", "500"),
        ("sensor.solar_energy_today", "0"),
        ("sensor.rest_of_the_home_today", "0"),
    ])
    .await?;
    let attribute = |name| home.attribute("sensor.solar_energy_today", name);
    assert_eq!(attribute("device_class"), json!("energy"));
    assert_eq!(attribute("state_class"), json!("total"));
    assert_eq!(attribute("unit_of_measurement"), json!("kWh"));
    // The hub is new: the day begins for it now.
    let began = attribute("last_reset");
    let began = began.as_str().unwrap_or_default();
    assert!(began.starts_with("2021-06-01T12:00:"), "{began}");
    // Every sensor belongs to the house, which is one device.
    let device = home.home.entities().get("sensor.grid_power");
    let device = device.and_then(|entity| entity.device_id);
    assert!(device.is_some());

    energy.stop().await;
    // It has ended when that returns.
    assert_eq!(
        home.state("sensor.solar_power").as_deref(),
        Some("unavailable")
    );
    home.stop().await
}

/// From the afternoon over midnight to the next noon, with a restart of the
/// hub in the evening. The meter in the garage begins again at 0.
#[tokio::test]
async fn the_kilowatt_hours_of_the_day() -> TestResult {
    let mut home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let energy = Energy::start(config(&home), &home.home)?;
    home.until_it_is("sensor.rest_of_the_home_today", "0")
        .await?;

    // 10 kWh from the roof and 1 from the grid; 3 to the grid, 4 into the
    // battery, and 2 to the car.
    home.clock.pass(minutes(8 * 60));
    home.says("sensor.garage_total", "7102", "kWh")?;
    say(
        &home,
        [
            "200", "1001", "2003", "0", "9010000", "0", "300", "324", "0",
        ],
    )?;
    let evening = [
        ("sensor.solar_energy_today", "10"),
        ("sensor.energy_from_the_grid_today", "1"),
        ("sensor.energy_to_the_grid_today", "3"),
        ("sensor.energy_into_the_battery_today", "4"),
        ("sensor.energy_from_the_battery_today", "0"),
        ("sensor.energy_for_the_car_today", "2"),
        ("sensor.rest_of_the_home_today", "2"),
    ];
    home.until_they_are(&evening).await?;

    energy.stop().await;
    home = home.restart().await?;
    let energy = Energy::start(config(&home), &home.home)?;
    home.until_it_is("sensor.solar_energy_today", "unknown")
        .await?;
    sensors(&home)?;
    home.says("sensor.garage_total", "0.5", "kWh")?;
    say(
        &home,
        [
            "200", "1002", "2003", "0", "9010000", "0", "303", "324", "0",
        ],
    )?;
    home.until_they_are(&[
        ("sensor.solar_energy_today", "10"),
        ("sensor.energy_for_the_car_today", "2.5"),
        ("sensor.energy_from_the_battery_today", "3"),
        ("sensor.rest_of_the_home_today", "5.5"),
    ])
    .await?;

    // Shortly before midnight, and then shortly after it.
    home.clock.pass(minutes(3 * 60 + 57));
    home.says("sensor.meter_in", "1002.1", "kWh")?;
    home.until_it_is("sensor.rest_of_the_home_today", "5.6")
        .await?;
    home.clock.pass(minutes(4));
    home.until_they_are(&[
        ("sensor.solar_energy_today", "0"),
        ("sensor.rest_of_the_home_today", "0"),
    ])
    .await?;
    let began = home.attribute("sensor.rest_of_the_home_today", "last_reset");
    assert_eq!(began, json!("2021-06-02T00:00:00+02:00"));
    home.says("sensor.meter_in", "1002.5", "kWh")?;
    home.until_it_is("sensor.rest_of_the_home_today", "0.4")
        .await?;
    energy.stop().await;
    home.stop().await
}

#[tokio::test]
async fn a_part_that_says_nothing_is_named() -> TestResult {
    let log = Log::listen();
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let energy = Energy::start(config(&home), &home.home)?;
    home.until_it_is("sensor.rest_of_the_home_power", "700")
        .await?;

    home.home.set_available("sensor.garage", false)?;
    home.home.set_available("sensor.garage_total", false)?;
    home.until_it_is("sensor.rest_of_the_home_power", "unknown")
        .await?;
    home.until_it_is("sensor.rest_of_the_home_today", "unknown")
        .await?;
    let missing = |id| home.attribute(id, "missing");
    assert_eq!(missing("sensor.rest_of_the_home_power"), json!(["Garage"]));
    let counter = json!(["Garage total"]);
    assert_eq!(missing("sensor.rest_of_the_home_today"), counter);
    assert_eq!(missing("sensor.energy_for_the_car_today"), counter);
    // The others go on.
    home.until_it_is("sensor.solar_power_to_spare", "500")
        .await?;
    assert_eq!(missing("sensor.solar_power_to_spare"), json!(null));
    home.clock.pass(minutes(9));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(log.lines(), [""; 0]);
    home.clock.pass(minutes(2));
    within("a line in the log", async {
        while log.lines().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;

    home.says("sensor.garage", "1.8", "kW")?;
    home.until_it_is("sensor.rest_of_the_home_power", "700")
        .await?;
    // A meter that is wired the wrong way around.
    home.says("sensor.meter", "-5000", "W")?;
    home.until_it_is("sensor.grid_power", "-5000").await?;
    // The inverter may be asked a few seconds after the meter.
    home.clock.pass(Duration::from_secs(50));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rest = home.state("sensor.rest_of_the_home_power");
    assert_eq!(rest.as_deref(), Some("700"));
    home.clock.pass(Duration::from_secs(11));
    home.until_it_is("sensor.rest_of_the_home_power", "unknown")
        .await?;
    let wrong = home.attribute("sensor.rest_of_the_home_power", "does_not_add_up");
    assert_eq!(wrong, json!(true));
    let said = "what the rest of your home takes is not known: nothing is heard of Garage";
    assert_eq!(log.lines(), [said], "and only once");
    energy.stop().await;
    home.stop().await
}

#[tokio::test]
async fn a_counter_nobody_has_named_is_missing_from_the_day() -> TestResult {
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let mut config = config(&home);
    if let Some(grid) = &mut config.grid {
        grid.given = None;
        grid.power.inverted = true;
    }
    let energy = Energy::start(config, &home.home)?;
    home.until_it_is("sensor.grid_power", "500").await?;
    home.until_it_is("sensor.rest_of_the_home_today", "unknown")
        .await?;
    let missing = home.attribute("sensor.rest_of_the_home_today", "missing");
    assert_eq!(missing, json!(["Meter (kWh)"]));
    home.until_it_is("sensor.solar_energy_today", "0").await?;
    energy.stop().await;
    home.stop().await
}

/// One inverter for the panels and the battery.
#[tokio::test]
async fn a_battery_behind_the_inverter_is_taken_off_the_roof() -> TestResult {
    let home = home_at(datetime!(2021-06-01 20:00 +2))?;
    say(
        &home,
        [
            "100", "1000", "2000", "3000", "9000000", "2400", "300", "320", "0",
        ],
    )?;
    let mut config = config(&home);
    config.batteries[0].behind = Some(0);
    config.cars.clear();
    config.language = Lang::De;
    let energy = Energy::start(config, &home.home)?;
    home.until_they_are(&[
        ("sensor.solarleistung", "600"),
        ("sensor.leistung_im_ubrigen_haus", "3100"),
        ("sensor.ubriges_haus_heute", "0"),
    ])
    .await?;
    assert_eq!(home.state("sensor.ladeleistung_auto"), None);
    // The inverter has given 5 kWh, 4 of them from the battery, which has
    // taken 2 at noon.
    say(
        &home,
        [
            "100", "1001", "2000", "3000", "9005000", "2400", "304", "322", "0",
        ],
    )?;
    home.until_they_are(&[
        ("sensor.solarenergie_heute", "3"),
        ("sensor.ubriges_haus_heute", "6"),
    ])
    .await?;
    energy.stop().await;
    home.stop().await
}

#[tokio::test]
async fn a_sensor_stands_for_one_part_only() -> TestResult {
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    let refused = |config| Energy::start(config, &home.home).err();
    let mut twice = config(&home);
    twice.cars[0].power = "sensor.roof".to_owned();
    let error = refused(twice).ok_or("it was taken")?;
    assert_eq!(error, EnergyError::NamedTwice("sensor.roof".to_owned()));
    let mut behind = config(&home);
    behind.batteries[0].behind = Some(1);
    assert_eq!(refused(behind), Some(EnergyError::NoSuchRoof(2)));
    let nothing = EnergyConfig::default();
    assert_eq!(refused(nothing), Some(EnergyError::NothingNamed));
    home.stop().await
}

/// A file that is not what it was is no reason to stand still.
#[tokio::test]
async fn a_damaged_file_begins_anew() -> TestResult {
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let config = config(&home);
    let file = config.file.clone().ok_or("no file")?;
    std::fs::write(&file, "{ \"solar")?;
    let energy = Energy::start(config, &home.home)?;
    home.until_it_is("sensor.solar_energy_today", "0").await?;
    energy.stop().await;
    let kept = std::fs::read_to_string(&file)?;
    assert!(kept.contains("solar_energy"), "{kept}");
    home.stop().await
}

/// Many hubs have their files on a card that wears out by writing.
#[tokio::test]
async fn the_file_is_not_written_at_every_change() -> TestResult {
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let config = config(&home);
    let file = config.file.clone().ok_or("no file")?;
    let energy = Energy::start(config, &home.home)?;
    home.until_it_is("sensor.solar_energy_today", "0").await?;
    within("the first file", async {
        while !file.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    let first = std::fs::read_to_string(&file)?;
    for energy in 1..6 {
        let counter = format!("{}", 9_000_000 + energy * 1000);
        home.says("sensor.roof_total", &counter, "Wh")?;
        home.until_it_is("sensor.solar_energy_today", &energy.to_string())
            .await?;
    }
    assert_eq!(std::fs::read_to_string(&file)?, first);
    energy.stop().await;
    assert_ne!(std::fs::read_to_string(&file)?, first);
    home.stop().await
}

/// A switch that notes what it is asked for.
struct Machine(UnboundedSender<Command>);

impl Control for Machine {
    fn command(&self, command: Command) -> cave_home_hub::BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move { noted.map_err(|_| ControlError::NotSupported) })
    }
}

const RULE: &str = r#"
- id: washing
  alias: "The washing machine runs on sun"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.solar_power_to_spare
      above: 1500
      for: "00:10:00"
  actions:
    - action: switch.turn_on
      target:
        entity_id: switch.washing_machine
"#;

/// Clouds come before ten minutes are over, and later the sun stays.
#[tokio::test]
async fn the_washing_machine_starts_when_there_is_sun_to_spare() -> TestResult {
    let home = home_at(datetime!(2021-06-01 11:00 +2))?;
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
    say(&home, NOON)?;
    let energy = Energy::start(config(&home), &home.home)?;
    let spare = "sensor.solar_power_to_spare";
    home.until_it_is(spare, "500").await?;

    home.says("sensor.meter", "-1800", "W")?;
    home.until_it_is(spare, "1800").await?;
    home.clock.pass(minutes(8));
    home.says("sensor.meter", "-900", "W")?;
    home.until_it_is(spare, "900").await?;
    home.clock.pass(minutes(8));
    home.says("sensor.meter", "-2100", "W")?;
    home.until_it_is(spare, "2100").await?;
    home.clock.pass(minutes(6));
    home.says("sensor.meter", "-1700", "W")?;
    home.until_it_is(spare, "1700").await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(asked.try_recv().is_err(), "it was six minutes");
    home.clock.pass(minutes(5));
    let command = within("the washing machine", asked.recv()).await?;
    assert_eq!(command, Some(Command::ON));
    energy.stop().await;
    home.stop().await
}

/// Rules are read as soon as it has started, and find its sensors.
#[tokio::test]
async fn the_sensors_are_there_after_the_first_look() -> TestResult {
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    let mut energy = Energy::start(config(&home), &home.home)?;
    within("the first look", energy.first_look()).await?;
    let spare = home.state("sensor.solar_power_to_spare");
    assert_eq!(spare.as_deref(), Some("500"));
    // Nobody waits for it twice.
    within("nothing", energy.first_look()).await?;
    energy.stop().await;
    home.stop().await
}

/// A slip in a name is told, also for a counter and in a house without a meter,
/// once for each. A sensor that is there and says nothing is no slip.
#[tokio::test]
async fn a_sensor_there_is_not_is_told() -> TestResult {
    let log = Log::listen();
    let home = home_at(datetime!(2021-06-01 12:00 +2))?;
    say(&home, NOON)?;
    home.home.set_available("sensor.garage", false)?;
    let mut config = config(&home);
    config.grid = None;
    config.roofs[0].energy = Some("sensor.rof_total".to_owned());
    let energy = Energy::start(config, &home.home)?;
    home.until_it_is("sensor.solar_energy_today", "unknown")
        .await?;
    home.clock.pass(minutes(9));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(log.lines(), [""; 0]);
    home.clock.pass(minutes(2));
    within("a line in the log", async {
        while log.lines().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(
        log.lines(),
        [
            "your home has no `sensor.rof_total`, which you have named for its energy — \
             `cave-home devices` shows what your sensors are called"
        ]
    );
    energy.stop().await;
    home.stop().await
}

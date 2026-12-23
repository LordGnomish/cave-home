// SPDX-License-Identifier: Apache-2.0
//! The forecast through the day. The test holds the clock of the home.

use cave_home_energy::Lang;
use cave_home_energy::testing::{Log, TestError, TestHome, TestResult, within};
use cave_home_solar_forecast::home::{Roofs, SolarForecast, SolarForecastConfig};
use serde_json::{Value, json};
use std::time::Duration;
use time::macros::datetime;

const TODAY: &str = "sensor.estimated_energy_production_today";
const TOMORROW: &str = "sensor.estimated_energy_production_tomorrow";
const LEFT: &str = "sensor.estimated_energy_production_remaining_today";
const THIS_HOUR: &str = "sensor.estimated_energy_production_this_hour";
const NEXT_HOUR: &str = "sensor.estimated_energy_production_next_hour";
const NOW: &str = "sensor.estimated_power_production_now";
const PEAK: &str = "sensor.highest_power_peak_time_today";
const REALLY: &str = "sensor.energy_produced_today";

const fn hours(count: u64) -> Duration {
    Duration::from_secs(count * 3600)
}

fn config(home: &TestHome, more: &str) -> Result<SolarForecastConfig, TestError> {
    let text = format!(
        "latitude: 52.5\nlongitude: 13.4\nroofs:\n  - modules_power: 6000\n    declination: 30\n    \
         azimuth: 180\n{more}"
    );
    Ok(SolarForecastConfig {
        file: Some(home.scratch.path().join("solar.json")),
        look: Duration::from_millis(10),
        ..SolarForecastConfig::of(Roofs::from_text(&text)?)
    })
}

fn number(home: &TestHome, id: &str) -> Result<f64, TestError> {
    Ok(home.state(id).ok_or("no state")?.parse()?)
}

/// The hours in the attribute `hours` of `id`.
fn by_hour(home: &TestHome, id: &str) -> Vec<(String, f64)> {
    let hours = home.attribute(id, "hours");
    let hours = hours.as_object().into_iter().flatten();
    hours
        .map(|(hour, energy)| (hour.clone(), energy.as_f64().unwrap_or(f64::NAN)))
        .collect()
}

#[tokio::test]
async fn a_clear_day_in_june() -> TestResult {
    let home = TestHome::at(datetime!(2021-06-21 10:30 +2), "Europe/Berlin")?;
    let forecast = SolarForecast::start(config(&home, "")?, &home.home)?;
    home.until(PEAK, |home| {
        home.state(PEAK).is_some_and(|state| state != "unknown")
    })
    .await?;
    let whole = number(&home, TODAY)?;
    assert!((30.0..50.0).contains(&whole), "{whole}");
    let hours_of_day = by_hour(&home, TODAY);
    assert_eq!(hours_of_day.len(), 24);
    assert_eq!(
        hours_of_day[0],
        ("2021-06-21T00:00:00+02:00".to_owned(), 0.0)
    );
    let sum: f64 = hours_of_day.iter().map(|(_, energy)| energy).sum();
    assert!((sum - whole).abs() < 0.02, "{sum} {whole}");
    assert!((number(&home, THIS_HOUR)? - hours_of_day[10].1).abs() < 0.001);
    assert!((number(&home, NEXT_HOUR)? - hours_of_day[11].1).abs() < 0.001);
    let left = number(&home, LEFT)?;
    let after: f64 = hours_of_day[11..].iter().map(|(_, energy)| energy).sum();
    assert!(after < left && left < after + hours_of_day[10].1);
    let power = number(&home, NOW)? / 1000.0;
    assert!((power - hours_of_day[10].1).abs() < 0.2, "{power}");
    // Noon by the sun is at eight past one there.
    let peak = home.state(PEAK).unwrap_or_default();
    assert!(peak.starts_with("2021-06-21T11:"), "{peak}");
    assert!(peak.ends_with("+00:00"), "{peak}");

    let has = |id, name| home.attribute(id, name);
    assert_eq!(has(TODAY, "clouds"), Value::Null);
    assert_eq!(has(TODAY, "device_class"), json!("energy"));
    assert_eq!(has(TODAY, "state_class"), Value::Null);
    assert_eq!(has(TODAY, "unit_of_measurement"), json!("kWh"));
    assert_eq!(has(PEAK, "device_class"), json!("timestamp"));
    let entity = home.home.entities().get(TODAY);
    let unique_id = entity.map(|entity| entity.unique_id);
    assert_eq!(unique_id.as_deref(), Some("energy_production_today"));
    assert_eq!(home.state(REALLY), None);

    // It is worked out anew every five minutes.
    home.clock.pass(Duration::from_secs(4 * 60));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!((number(&home, LEFT)? - left).abs() < 1e-9);
    home.clock.pass(Duration::from_secs(2 * 60));
    home.until("less is left", |home| {
        number(home, LEFT).is_ok_and(|now| now < left)
    })
    .await?;

    // What was tomorrow is today, and at night nothing comes.
    let tomorrow = number(&home, TOMORROW)?;
    home.clock.pass(hours(14));
    home.until_it_is(TODAY, &tomorrow.to_string()).await?;
    home.until_it_is(NOW, "0").await?;
    assert!((number(&home, LEFT)? - tomorrow).abs() < 0.002);
    forecast.stop().await;
    // It has ended when that returns.
    assert_eq!(home.state(TODAY).as_deref(), Some("unavailable"));
    home.stop().await
}

/// The hours are those of the clocks of the house.
#[tokio::test]
async fn a_day_on_which_the_clocks_are_turned() -> TestResult {
    let home = TestHome::at(datetime!(2021-03-27 12:00 +1), "Europe/Berlin")?;
    let config = SolarForecastConfig {
        language: Lang::De,
        ..config(&home, "")?
    };
    let forecast = SolarForecast::start(config, &home.home)?;
    let tomorrow = "sensor.erwartete_solarenergie_morgen";
    home.until(tomorrow, |home| {
        home.state(tomorrow).is_some_and(|state| state != "unknown")
    })
    .await?;
    let hours_of_day = by_hour(&home, tomorrow);
    let names: Vec<&str> = hours_of_day.iter().map(|(hour, _)| hour.as_str()).collect();
    assert_eq!(names.len(), 23);
    assert_eq!(
        names[..3],
        [
            "2021-03-28T00:00:00+01:00",
            "2021-03-28T01:00:00+01:00",
            "2021-03-28T03:00:00+02:00"
        ]
    );
    forecast.stop().await;
    home.stop().await
}

#[tokio::test]
async fn clouds_come_from_sensors() -> TestResult {
    let home = TestHome::at(datetime!(2021-06-21 10:30 +2), "Europe/Berlin")?;
    let [today, tomorrow] = [
        home.sensor("Clouds today")?,
        home.sensor("Clouds tomorrow")?,
    ];
    home.says(&today, "0", "%")?;
    let more = "clouds:\n  today: sensor.clouds_today\n  tomorrow: sensor.clouds_tomorrow\n";
    let forecast = SolarForecast::start(config(&home, more)?, &home.home)?;
    home.until("a forecast", |home| {
        home.state(TODAY).is_some_and(|state| state != "unknown")
    })
    .await?;
    let clear = number(&home, TODAY)?;
    assert_eq!(home.attribute(TODAY, "clouds"), json!(0.0));
    // Nobody has said how tomorrow is, and nobody guesses.
    home.until_it_is(TOMORROW, "unknown").await?;
    assert_eq!(
        home.attribute(TOMORROW, "missing"),
        json!(["Clouds tomorrow"])
    );
    assert_eq!(home.attribute(TOMORROW, "hours"), Value::Null);
    home.says(&tomorrow, "100", "%")?;
    home.until("a forecast for tomorrow", |home| {
        home.attribute(TOMORROW, "clouds") == json!(100.0)
    })
    .await?;
    let cloudy = number(&home, TOMORROW)?;
    assert!(cloudy < 0.3 * clear, "{cloudy} {clear}");
    home.says(&today, "120", "%")?;
    for id in [TODAY, LEFT, THIS_HOUR, NOW] {
        home.until_it_is(id, "unknown").await?;
    }
    forecast.stop().await;
    home.stop().await
}

/// What the roofs make, hour by hour, with a restart of the hub in between and
/// a counter that begins again at 0 at midnight.
#[tokio::test]
async fn what_really_came() -> TestResult {
    let mut home = TestHome::at(datetime!(2021-06-21 08:50 +2), "Europe/Berlin")?;
    let more = "production:\n  - sensor.roof\n  - sensor.balcony\n";
    let say = |home: &TestHome, roof: &str, balcony: &str| {
        home.sensor("Roof")?;
        home.sensor("Balcony")?;
        home.says("sensor.roof", roof, "kWh")?;
        home.says("sensor.balcony", balcony, "Wh")
    };
    home.sensor("Roof")?;
    let mut forecast = SolarForecast::start(config(&home, more)?, &home.home)?;
    home.until_it_is(REALLY, "unknown").await?;
    let missing = home.attribute(REALLY, "missing");
    assert_eq!(missing, json!(["Roof", "sensor.balcony"]));
    say(&home, "1000", "500")?;
    home.until_it_is(REALLY, "0").await?;
    say(&home, "1000.5", "600")?;
    home.until_it_is(REALLY, "0.6").await?;
    home.clock.pass(Duration::from_secs(8 * 60));
    say(&home, "1000.6", "600")?;
    home.until_it_is(REALLY, "0.7").await?;
    home.clock.pass(Duration::from_secs(4 * 60));
    say(&home, "1002.5", "600")?;
    home.until_it_is(REALLY, "2.6").await?;
    let hour = |hour: &str, energy: f64| (format!("2021-06-21T{hour}:00:00+02:00"), energy);
    assert_eq!(by_hour(&home, REALLY), [hour("08", 0.7), hour("09", 1.9)]);
    let expected = home.attribute(REALLY, "expected").as_f64();
    let expected = expected.ok_or("nothing was expected")?;
    // Ten minutes in the morning.
    assert!((0.3..1.0).contains(&expected), "{expected}");
    home.clock.pass(Duration::from_secs(60));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(home.attribute(REALLY, "expected").as_f64(), Some(expected));
    let began = home.attribute(REALLY, "last_reset");
    let began = began.as_str().unwrap_or_default();
    assert!(began.starts_with("2021-06-21T08:50:"), "{began}");

    forecast.stop().await;
    home = home.restart().await?;
    home.clock.pass(hours(3));
    say(&home, "1008.5", "600")?;
    forecast = SolarForecast::start(config(&home, more)?, &home.home)?;
    home.until_it_is(REALLY, "8.6").await?;
    // Into which hours the 6 kWh belong nobody knows.
    assert_eq!(by_hour(&home, REALLY), [hour("08", 0.7), hour("09", 1.9)]);
    say(&home, "1009", "600")?;
    home.until_it_is(REALLY, "9.1").await?;
    let last = by_hour(&home, REALLY).pop();
    assert_eq!(last, Some(hour("12", 0.5)));

    // The next day, seen from shortly before midnight on.
    home.clock.pass(hours(11) + Duration::from_secs(55 * 60));
    say(&home, "1009.5", "600")?;
    home.until_it_is(REALLY, "9.6").await?;
    home.clock.pass(Duration::from_secs(4 * 60));
    say(&home, "1009.5", "0")?;
    home.until_it_is(REALLY, "0").await?;
    let began = home.attribute(REALLY, "last_reset");
    assert_eq!(began, json!("2021-06-22T00:00:00+02:00"));
    home.clock.pass(hours(9));
    say(&home, "1009.5", "250")?;
    home.until_it_is(REALLY, "0.25").await?;
    within("the stop", forecast.stop()).await?;
    home.stop().await
}

/// Rules are read as soon as it has started, and find its sensors.
#[tokio::test]
async fn the_sensors_are_there_after_the_first_look() -> TestResult {
    let home = TestHome::at(datetime!(2021-06-21 10:30 +2), "Europe/Berlin")?;
    let mut forecast = SolarForecast::start(config(&home, "")?, &home.home)?;
    within("the first look", forecast.first_look()).await?;
    assert!(home.state(TODAY).is_some_and(|state| state != "unknown"));
    // Nobody waits for it twice.
    within("nothing", forecast.first_look()).await?;
    forecast.stop().await;
    home.stop().await
}

/// A slip in a name is told, once for each.
#[tokio::test]
async fn a_sensor_there_is_not_is_told() -> TestResult {
    let log = Log::listen();
    let home = TestHome::at(datetime!(2021-06-21 10:30 +2), "Europe/Berlin")?;
    home.sensor("Roof")?;
    let more = "clouds:\n  today: sensor.cluods\nproduction:\n  - sensor.roof\n  - sensor.rof\n";
    let forecast = SolarForecast::start(config(&home, more)?, &home.home)?;
    home.until_it_is(REALLY, "unknown").await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(log.lines(), [""; 0]);
    home.clock.pass(Duration::from_secs(11 * 60));
    within("the lines in the log", async {
        while log.lines().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let line = |id: &str| {
        format!(
            "your home has no `{id}`, which you have named for the forecast — `cave-home devices` \
             shows what your sensors are called"
        )
    };
    assert_eq!(log.lines(), [line("sensor.cluods"), line("sensor.rof")]);
    forecast.stop().await;
    home.stop().await
}

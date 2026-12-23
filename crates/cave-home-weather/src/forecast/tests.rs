// SPDX-License-Identifier: Apache-2.0
//! Answers in the form of MET Norway, with a weather that was made up here.

use super::{Forecast, HOUR};
use cave_home_hub::{Clock, TestClock};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const START: OffsetDateTime = datetime!(2027-01-05 6:00 UTC);

fn text(at: OffsetDateTime) -> Result<String, time::error::Format> {
    at.format(&Rfc3339)
}

/// A moment with a temperature.
fn entry(at: OffsetDateTime, temperature: f64) -> Result<Value, time::error::Format> {
    let details = json!({ "air_temperature": temperature });
    Ok(json!({ "time": text(at)?, "data": { "instant": { "details": details } } }))
}

/// What `hours` from there on bring.
fn next(entry: &mut Value, hours: u32, symbol: &str, details: &Value) {
    let next = json!({ "summary": { "symbol_code": symbol }, "details": details });
    entry["data"][format!("next_{hours}_hours")] = next;
}

fn read(entries: &[Value]) -> Result<Forecast, String> {
    let answer = json!({ "type": "Feature", "properties": { "timeseries": entries } });
    Forecast::read(answer.to_string().as_bytes()).ok_or_else(|| "no forecast".to_owned())
}

fn clock(zone: &str) -> Result<Clock, Box<dyn std::error::Error>> {
    Ok(TestClock::at(START).clock().in_zone(zone)?)
}

/// One `name` out of each of `all`.
fn each<'v>(all: &'v [Value], name: &str) -> Vec<&'v Value> {
    all.iter().map(|one| &one[name]).collect()
}

fn full() -> Result<Value, time::error::Format> {
    let mut full = entry(START, -0.04)?;
    full["data"]["instant"]["details"] = json!({
        "air_temperature": -0.04,
        "apparent_air_temperature": -4.26,
        "dew_point_temperature": -1.5,
        "relative_humidity": 88.6,
        "air_pressure_at_sea_level": 1012.3,
        "cloud_area_fraction": 97.5,
        "ultraviolet_index_clear_sky": 0.3,
        "wind_speed": 3.9,
        "wind_speed_of_gust": 8.0,
        "wind_from_direction": 201.4,
        "fog_area_fraction": 0.0,
    });
    next(
        &mut full,
        1,
        "heavysnow",
        &json!({ "precipitation_amount": 1.25, "probability_of_precipitation": 71.5 }),
    );
    next(
        &mut full,
        6,
        "cloudy",
        &json!({ "precipitation_amount": 5.0 }),
    );
    Ok(full)
}

#[test]
fn everything_that_is_said() -> TestResult {
    let forecast = read(&[full()?])?;
    let now = forecast.now(START.unix_timestamp()).ok_or("nothing")?;
    let mut expected = json!({
        "temperature": 0.0,
        "apparent_temperature": -4.3,
        "dew_point": -1.5,
        "humidity": 89,
        "pressure": 1012.3,
        "cloud_coverage": 97.5,
        "uv_index": 0.3,
        "wind_speed": 14.04,
        "wind_gust_speed": 28.8,
        "wind_bearing": 201.4,
    });
    assert_eq!(now.condition, Some("snowy"));
    // There is no temperature of minus nothing.
    assert_eq!(now.attributes["temperature"].to_string(), "0.0");
    assert_eq!(Value::Object(now.attributes), expected);
    expected["datetime"] = json!("2027-01-05T06:00:00+00:00");
    expected["condition"] = json!("snowy");
    expected["precipitation"] = json!(1.25);
    expected["precipitation_probability"] = json!(72);
    assert_eq!(forecast.hourly(START.unix_timestamp()), [expected]);
    Ok(())
}

/// What is not known is not said, and what makes no sense neither.
#[test]
fn what_is_missing() -> TestResult {
    let bare = json!({ "time": "2027-01-05T06:00:00Z", "data": { "instant": {} } });
    let forecast = read(&[bare])?;
    let now = forecast.now(START.unix_timestamp()).ok_or("nothing")?;
    assert_eq!((now.condition, now.attributes.len()), (None, 0));
    assert_eq!(forecast.hourly(START.unix_timestamp()), [] as [Value; 0]);
    let mut odd = entry(START, 1e30)?;
    next(
        &mut odd,
        1,
        "frogs",
        &json!({ "precipitation_amount": null }),
    );
    let forecast = read(&[odd])?;
    let expected = json!({ "datetime": "2027-01-05T06:00:00+00:00" });
    assert_eq!(forecast.hourly(START.unix_timestamp()), [expected]);
    // A symbol that nobody knows, and one for a longer time.
    let mut odd = entry(START, 1.0)?;
    next(&mut odd, 1, "frogs", &json!({}));
    next(&mut odd, 6, "fog", &json!({}));
    let now = read(&[odd])?.now(START.unix_timestamp());
    assert_eq!(now.and_then(|now| now.condition), Some("fog"));
    Ok(())
}

#[test]
fn what_is_no_forecast() -> TestResult {
    for text in [
        "",
        "{",
        "[]",
        "{}",
        "<html></html>",
        r#"{"properties": {}}"#,
        r#"{"properties": {"timeseries": []}}"#,
        r#"{"properties": {"timeseries": [{"time": "soon", "data": {"instant": {}}}, 7]}}"#,
    ] {
        assert_eq!(Forecast::read(text.as_bytes()), None, "{text}");
    }
    // One moment that makes no sense does not take the others with it. They can
    // come in any order, and twice.
    let mut entries = vec![json!("?")];
    for (hour, temperature) in [(2, 3.0), (0, 1.0), (1, 2.0), (2, 3.0)] {
        let mut one = entry(START + time::Duration::hours(hour), temperature)?;
        next(&mut one, 1, "rain", &json!({}));
        entries.push(one);
    }
    let hourly = read(&entries)?.hourly(START.unix_timestamp());
    assert_eq!(each(&hourly, "temperature"), [1.0, 2.0, 3.0]);
    Ok(())
}

/// Each moment is said until the next one, and the last for an hour.
#[test]
fn from_moment_to_moment() -> TestResult {
    let hour = time::Duration::HOUR;
    let forecast = read(&[
        entry(START, 1.0)?,
        entry(START + hour, 2.0)?,
        entry(START + 7 * hour, 8.0)?,
    ])?;
    let at = |second: i64| {
        let now = forecast.now(START.unix_timestamp() + second)?;
        let until = now.until - START.unix_timestamp();
        Some((now.attributes["temperature"].as_f64()?, until))
    };
    for (second, expected) in [
        (-HOUR - 1, None),
        (-HOUR, Some((1.0, HOUR))),
        (0, Some((1.0, HOUR))),
        (HOUR - 1, Some((1.0, HOUR))),
        (HOUR, Some((2.0, 7 * HOUR))),
        (7 * HOUR - 1, Some((2.0, 7 * HOUR))),
        (7 * HOUR, Some((8.0, 8 * HOUR))),
        (8 * HOUR - 1, Some((8.0, 8 * HOUR))),
        (8 * HOUR, None),
    ] {
        assert_eq!(at(second), expected, "{second}");
    }
    let clock = clock("UTC")?;
    let behind = START.unix_timestamp() + 8 * HOUR;
    assert!(forecast.hourly(behind).is_empty() && forecast.daily(&clock, behind).is_empty());
    Ok(())
}

/// Hours from six o'clock on until the next day at noon, and then every six
/// hours, `sixes` times. It rains a tenth of a millimetre in every hour.
fn some_days(sixes: i64) -> Result<Vec<Value>, time::error::Format> {
    let mut entries = Vec::new();
    for hour in 0..30_i32 {
        let mut one = entry(START + time::Duration::hours(hour.into()), hour.into())?;
        one["data"]["instant"]["details"]["wind_speed"] = json!(f64::from(hour) / 10.0);
        let rain = json!({ "precipitation_amount": 0.1, "probability_of_precipitation": hour });
        next(&mut one, 1, "lightrain", &rain);
        // The hours from 18 on end at midnight, and those after them behind it.
        let highest = match hour {
            12 => 26.5,
            13..18 => 40.0,
            _ => 25.5,
        };
        let six = json!({ "precipitation_amount": 0.6, "air_temperature_max": highest });
        next(&mut one, 6, "cloudy", &six);
        entries.push(one);
    }
    for six in 5..5 + sixes {
        let mut one = entry(START + time::Duration::hours(six * 6), 5.0)?;
        let rain = json!({
            "precipitation_amount": 0.6,
            "probability_of_precipitation": 90,
            "air_temperature_max": 9.0,
            "air_temperature_min": -9.0,
        });
        next(&mut one, 6, "rain", &rain);
        next(&mut one, 12, "fog", &json!({}));
        entries.push(one);
    }
    // The last one says nothing about what is to come.
    entries.push(entry(START + time::Duration::hours(30 + 6 * sixes), 30.0)?);
    Ok(entries)
}

#[test]
fn days() -> TestResult {
    let forecast = read(&some_days(4)?)?;
    let days = forecast.daily(&clock("UTC")?, START.unix_timestamp() + 3 * HOUR + 59);
    assert_eq!(
        each(&days, "datetime"),
        ["2027-01-05T12:00:00+00:00", "2027-01-06T12:00:00+00:00"],
        "the day on which it ends at noon has no afternoon"
    );
    assert_eq!(each(&days, "condition"), ["cloudy", "rainy"]);
    // Six hours that go on behind midnight are not those of the day.
    assert_eq!(each(&days, "temperature"), [26.5, 29.0]);
    assert_eq!(each(&days, "templow"), [3.0, -9.0]);
    // From nine o'clock on, and then each hour once.
    assert_eq!(each(&days, "precipitation"), [1.5, 2.4]);
    assert_eq!(each(&days, "precipitation_probability"), [17, 90]);
    assert_eq!(each(&days, "wind_speed"), [6.12, 10.44]);
    // In the evening the day is still there with what is left of it.
    let days = forecast.daily(&clock("UTC")?, START.unix_timestamp() + 17 * HOUR);
    assert_eq!(days[0]["datetime"], "2027-01-05T12:00:00+00:00");
    assert_eq!(days[0]["precipitation"], 0.1);
    Ok(())
}

/// What falls in six hours is not counted again hour by hour.
#[test]
fn each_hour_counts_once() -> TestResult {
    let mut entries = vec![entry(START, 1.0)?];
    next(
        &mut entries[0],
        6,
        "rain",
        &json!({ "precipitation_amount": 6.0 }),
    );
    for hour in 1..8 {
        let mut one = entry(START + time::Duration::hours(hour), 1.0)?;
        next(&mut one, 1, "rain", &json!({ "precipitation_amount": 1.0 }));
        entries.push(one);
    }
    let days = read(&entries)?.daily(&clock("UTC")?, START.unix_timestamp());
    assert_eq!(each(&days, "precipitation"), [8.0]);
    Ok(())
}

/// Six hours can have begun yesterday. They are not a day of their own.
#[test]
fn days_begin_at_midnight_of_the_home() -> TestResult {
    let forecast = read(&some_days(5)?)?;
    // It is 1:30 in Istanbul, and the six hours began at 21:00.
    let second = datetime!(2027-01-06 22:30 UTC).unix_timestamp();
    let days = forecast.daily(&clock("Europe/Istanbul")?, second);
    assert_eq!(each(&days, "datetime"), ["2027-01-07T09:00:00+00:00"]);
    // Midnight is three hours earlier there than in Greenwich.
    let days = forecast.daily(&clock("Europe/Istanbul")?, START.unix_timestamp());
    assert_eq!(each(&days, "precipitation"), [1.5, 2.7, 1.8]);
    Ok(())
}

/// Days with 23 and with 25 hours.
#[test]
fn nights_in_which_clocks_are_turned() -> TestResult {
    for (start, noons, rain) in [
        (
            datetime!(2027-03-26 23:00 UTC),
            ["2027-03-27T11:00:00+00:00", "2027-03-28T10:00:00+00:00"],
            [24.0, 23.0],
        ),
        (
            datetime!(2027-10-29 22:00 UTC),
            ["2027-10-30T10:00:00+00:00", "2027-10-31T11:00:00+00:00"],
            [24.0, 25.0],
        ),
    ] {
        let hours = (0..49).map(|hour| {
            let mut one = entry(start + time::Duration::hours(hour), 1.0)?;
            next(&mut one, 1, "rain", &json!({ "precipitation_amount": 1.0 }));
            Ok(one)
        });
        let hours = hours.collect::<Result<Vec<_>, time::error::Format>>()?;
        let days = read(&hours)?.daily(&clock("Europe/Berlin")?, start.unix_timestamp());
        assert_eq!(each(&days[..2], "datetime"), noons);
        assert_eq!(each(&days[..2], "precipitation"), rain);
    }
    Ok(())
}

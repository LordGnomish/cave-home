// SPDX-License-Identifier: Apache-2.0
//! The sun over places from Tromsø to Ushuaia, compared with `astral` 2.2,
//! which Home Assistant 2026.5.2 calculates with.
//!
//! `year.txt` has a line for every day of 2021 and every place: the seconds
//! from midnight UTC to dawn, sunrise, noon, sunset, dusk and midnight, `-` for
//! what is not on that day. `positions.txt` has moments of that year with the
//! elevation and the azimuth of the sun.

use cave_home_automation::place::Place;
use cave_home_automation::sun::{self, Light, SunEvent};
use time::macros::date;
use time::{Duration, OffsetDateTime, Time};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const EVENTS: [SunEvent; 6] = [
    SunEvent::Dawn(Light::Civil),
    SunEvent::Sunrise,
    SunEvent::Noon,
    SunEvent::Sunset,
    SunEvent::Dusk(Light::Civil),
    SunEvent::Midnight,
];

/// `Istanbul 41.01 28.98 40`: a name, a latitude, a longitude and a height.
fn place(line: &str) -> Result<Place, Box<dyn std::error::Error>> {
    let numbers: Result<Vec<f64>, _> = line.split(' ').skip(1).map(str::parse).collect();
    match numbers?.as_slice() {
        [latitude, longitude, height] => Ok(Place::new(*latitude, *longitude, *height)?),
        _ => Err(line.into()),
    }
}

/// What each line of a file says about the place whose name stands above it.
fn by_place(
    text: &str,
) -> impl Iterator<Item = Result<(&str, Place, Vec<&str>), Box<dyn std::error::Error>>> {
    let starts = text
        .lines()
        .enumerate()
        .filter(|(_, line)| line.starts_with(|c: char| c.is_ascii_alphabetic()));
    starts.map(move |(number, line)| {
        let lines = text.lines().skip(number + 1);
        let lines = lines.take_while(|line| !line.starts_with(|c: char| c.is_ascii_alphabetic()));
        Ok((line, place(line)?, lines.collect()))
    })
}

#[test]
fn a_whole_year_is_that_of_astral() -> TestResult {
    let mut places = 0;
    for found in by_place(include_str!("year.txt")) {
        let (name, place, lines) = found?;
        assert_eq!(lines.len(), 365, "{name}");
        places += 1;
        for (day, line) in (0..).zip(lines) {
            let date = date!(2021 - 01 - 01) + Duration::days(day);
            let start = date.with_time(Time::MIDNIGHT).assume_utc();
            for (event, expected) in EVENTS.into_iter().zip(line.split(' ')) {
                let found = sun::on(event, date, &place);
                let found = found.map(|found| (found - start).as_seconds_f64());
                let expected: Option<f64> = expected.parse().ok();
                let is_same = match (found, expected) {
                    (Some(found), Some(expected)) => (found - expected).abs() <= 1.0,
                    (found, expected) => found.is_none() && expected.is_none(),
                };
                assert!(
                    is_same,
                    "{name}, {date}, {event:?}: {found:?}, not {expected:?}"
                );
            }
        }
    }
    assert_eq!(places, 6);
    Ok(())
}

#[test]
fn the_sun_stands_where_astral_sees_it() -> TestResult {
    let mut moments = 0;
    for found in by_place(include_str!("positions.txt")) {
        let (name, place, lines) = found?;
        for line in lines {
            let mut parts = line.split(' ');
            let mut number = || parts.next().ok_or("three numbers");
            let moment = OffsetDateTime::from_unix_timestamp(number()?.parse()?)?;
            let (elevation, azimuth): (f64, f64) = (number()?.parse()?, number()?.parse()?);
            let found = sun::position(moment, &place);
            let aside = (found.azimuth - azimuth).rem_euclid(360.0);
            assert!(
                (found.elevation - elevation).abs() < 0.001 && aside.min(360.0 - aside) < 0.001,
                "{name}, {moment}: {found:?}, not {elevation} and {azimuth}"
            );
            moments += 1;
        }
    }
    assert_eq!(moments, 8 * 67);
    Ok(())
}

/// In Tromsø the sun sets for the last time in the middle of May, a little
/// after midnight, and again at the end of July.
#[test]
fn the_next_sunset_can_be_months_away() -> TestResult {
    let tromso = Place::new(69.65, 18.96, 10.0)?;
    let year = by_place(include_str!("year.txt"))
        .next()
        .ok_or("a year")??;
    let is_sunset = |line: &&str| line.split(' ').nth(3) != Some("-");
    let midsummer = date!(2021 - 06 - 21);
    let days_until = year.2.iter().skip(171).take_while(|line| !is_sunset(line));
    let expected = midsummer + Duration::days(days_until.count().try_into()?);
    let noon = midsummer.midnight().assume_utc() + Duration::hours(12);
    let found = sun::next(SunEvent::Sunset, noon, &tromso).ok_or("a sunset")?;
    assert_eq!(found.date(), expected);
    assert!(found - noon > Duration::days(30));
    // The next one is behind the moment, not in it.
    let after = sun::next(SunEvent::Sunset, found, &tromso).ok_or("another sunset")?;
    assert!(after - found > Duration::hours(20));
    Ok(())
}

/// The next event is the first one behind a moment, on whatever date of UTC it
/// belongs to: in Honolulu the sun sets on the next one, in Auckland it rises
/// on the one before.
#[test]
fn the_next_event_is_the_first_one() -> TestResult {
    let first = date!(2021 - 01 - 01);
    for found in by_place(include_str!("year.txt")) {
        let (name, place, _) = found?;
        for event in EVENTS {
            let days = (-3..400).map(|day| first + Duration::days(day));
            let events: Vec<OffsetDateTime> = days
                .filter_map(|date| sun::on(event, date, &place))
                .collect();
            for hours in (0..340 * 24).step_by(31) {
                let moment = first.midnight().assume_utc() + Duration::hours(hours);
                let expected = events.iter().filter(|event| **event > moment).min();
                assert_eq!(
                    sun::next(event, moment, &place).as_ref(),
                    expected,
                    "{name}, {event:?}, {moment}"
                );
            }
        }
    }
    Ok(())
}

/// Close to the pole the sun rises once a year. Exactly there the formulas may
/// not find that day, and that is an answer as well.
#[test]
fn the_far_north_has_a_sunrise() -> TestResult {
    let winter = date!(2021 - 12 - 24).midnight().assume_utc();
    let longyearbyen = Place::new(78.22, 15.65, 30.0)?;
    let sunrise = sun::next(SunEvent::Sunrise, winter, &longyearbyen).ok_or("a sunrise")?;
    assert_eq!(sunrise.date(), date!(2022 - 02 - 19));
    let pole = Place::new(90.0, 0.0, 0.0)?;
    assert!(sun::next(SunEvent::Noon, winter, &pole).is_some());
    let _ = sun::next(SunEvent::Sunrise, winter, &pole);
    Ok(())
}

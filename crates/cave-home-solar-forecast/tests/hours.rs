// SPDX-License-Identifier: Apache-2.0
//! What roofs make by the hours of the clock.

use cave_home_solar_forecast::hours::{energy_between, peak_between, power_at};
use cave_home_solar_forecast::{PvArray, Site, forecast_day};
use time::OffsetDateTime;
use time::macros::datetime;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn berlin() -> Result<Site, Box<dyn std::error::Error>> {
    Ok(Site::new(52.5, 13.4)?)
}

const fn unix(moment: OffsetDateTime) -> i64 {
    moment.unix_timestamp()
}

#[test]
fn the_hours_of_a_day_are_the_day() -> TestResult {
    let roof = PvArray::new(6.0, 30.0, 180.0, 0.85)?;
    let start = unix(datetime!(2021-06-21 00:00 +2));
    let site = berlin()?;
    let hours = (0..24).map(|hour| start + hour * 3600);
    let sum: f64 = hours
        .map(|hour| energy_between(site, &[roof], hour, hour + 3600, 0.0))
        .sum();
    let day = energy_between(berlin()?, &[roof], start, start + 24 * 3600, 0.0);
    assert!((sum - day).abs() < 1e-9);
    // The other way to the same number goes by the time of the sun.
    let by_sun = forecast_day(berlin()?, roof, 172, 0.0, 0.05)?.energy_kwh;
    assert!((day - by_sun).abs() / by_sun < 0.01, "{day} {by_sun}");
    Ok(())
}

/// The sun moves on within a step, and what it gives in the middle counts.
#[test]
fn a_step_is_worth_what_its_middle_gives() -> TestResult {
    let site = berlin()?;
    let roof = [PvArray::new(6.0, 30.0, 180.0, 0.85)?];
    let start = unix(datetime!(2021-06-21 09:00 +2));
    let near = |one: f64, other: f64| (one - other).abs() < 1e-12;
    let whole = energy_between(site, &roof, start, start + 300, 0.0);
    let middle = power_at(site, &roof, start + 150, 0.0);
    assert!(near(whole, middle / 12.0));
    // Six minutes are a step of five and one of one.
    let longer = energy_between(site, &roof, start, start + 360, 0.0);
    let middle = power_at(site, &roof, start + 330, 0.0);
    assert!(near(longer, whole + middle / 60.0));
    assert!(near(energy_between(site, &roof, start, start, 0.0), 0.0));
    Ok(())
}

#[test]
fn a_roof_to_the_east_has_its_peak_before_one_to_the_west() -> TestResult {
    let site = berlin()?;
    let roof = |azimuth| PvArray::new(5.0, 35.0, azimuth, 0.85);
    let start = unix(datetime!(2021-06-21 00:00 +2));
    let end = start + 24 * 3600;
    let peak = |roofs: &[PvArray]| peak_between(site, roofs, start, end);
    let (east, west) = (roof(90.0)?, roof(270.0)?);
    let noon = unix(datetime!(2021-06-21 13:08 +2));
    let [Some(morning), Some(evening)] = [peak(&[east]), peak(&[west])] else {
        return Err("no peak".into());
    };
    assert!(morning < noon - 3600 && noon + 3600 < evening);
    // Two roofs give what both give.
    let at = noon - 7200;
    let both = power_at(site, &[east, west], at, 0.0);
    let sum = power_at(site, &[east], at, 0.0) + power_at(site, &[west], at, 0.0);
    assert!((both - sum).abs() < 1e-12);
    assert_eq!(peak(&[]), None);
    Ok(())
}

#[test]
fn clouds_and_the_night_take_it_away() -> TestResult {
    let site = berlin()?;
    let roof = [PvArray::new(6.0, 30.0, 180.0, 0.85)?];
    let noon = unix(datetime!(2021-06-21 13:00 +2));
    let clear = power_at(site, &roof, noon, 0.0);
    assert!((4.0..6.0).contains(&clear), "{clear}");
    let cloudy = power_at(site, &roof, noon, 1.0);
    assert!(cloudy < 0.3 * clear);
    let night = unix(datetime!(2021-06-21 01:00 +2));
    assert!(energy_between(site, &roof, night, night + 3600, 0.0).abs() < f64::EPSILON);
    Ok(())
}

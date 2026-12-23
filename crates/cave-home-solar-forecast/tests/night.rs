// SPDX-License-Identifier: Apache-2.0
//! When an inverter may be asleep.

use cave_home_solar_forecast::Site;
use cave_home_solar_forecast::night::{day_of_year, may_sleep, sun_at};
use time::OffsetDateTime;
use time::macros::datetime;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn berlin() -> Result<Site, Box<dyn std::error::Error>> {
    Ok(Site::new(52.5, 13.4)?)
}

/// Every day of 800 years, against another calendar.
#[test]
fn every_day_has_its_number_in_the_year() -> TestResult {
    let mut date = time::macros::date!(1700 - 01 - 01);
    let start = time::macros::date!(1970 - 01 - 01);
    while date.year() < 2500 {
        let days = (date - start).whole_days();
        assert_eq!(day_of_year(days), date.ordinal(), "{date}");
        date = date.next_day().ok_or("the end of the calendar")?;
    }
    Ok(())
}

/// The almanac has the sun of 21 June 2021 up from 4:43 to 21:33 in Berlin,
/// and 61 degrees high at noon, which is at 13:08.
#[test]
fn the_sun_is_where_the_almanac_has_it() -> TestResult {
    let height = |moment: OffsetDateTime| -> Result<f64, Box<dyn std::error::Error>> {
        Ok(sun_at(berlin()?, moment.unix_timestamp()).elevation_deg)
    };
    assert!((height(datetime!(2021-06-21 13:08 +2))? - 60.9).abs() < 0.3);
    // The almanac counts the rim of the sun and what the air bends.
    assert!((height(datetime!(2021-06-21 04:43 +2))? + 0.83).abs() < 0.4);
    assert!((height(datetime!(2021-06-21 21:33 +2))? + 0.83).abs() < 0.4);
    Ok(())
}

#[test]
fn an_inverter_sleeps_at_night_and_not_at_noon() -> TestResult {
    let site = Some(berlin()?);
    let night = datetime!(2021-06-21 23:30 +2).unix_timestamp();
    let noon = datetime!(2021-06-21 13:00 +2).unix_timestamp();
    // The sun is 5 degrees high.
    let evening = datetime!(2021-06-21 20:45 +2).unix_timestamp();
    assert!(may_sleep(site, None, night));
    assert!(!may_sleep(site, Some(noon - 60), noon));
    assert!(!may_sleep(site, None, evening));
    assert!(may_sleep(site, Some(evening - 60), evening));
    Ok(())
}

#[test]
fn without_a_place_the_last_word_counts_for_a_day() {
    let evening = datetime!(2021-12-21 16:00 +1).unix_timestamp();
    assert!(!may_sleep(None, None, evening));
    assert!(may_sleep(None, Some(evening), evening));
    assert!(may_sleep(None, Some(evening), evening + 17 * 3600));
    assert!(!may_sleep(None, Some(evening), evening + 24 * 3600));
    // The clock was set back.
    assert!(!may_sleep(None, Some(evening), evening - 60));
}

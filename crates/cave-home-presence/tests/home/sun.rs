// SPDX-License-Identifier: Apache-2.0
//! `sun.sun`, and rules by the sun.

use crate::support::{Rig, TestError, TestResult, has_run, square, within};
use cave_home_automation::place::Place;
use cave_home_hub::Command;
use cave_home_presence::PresenceConfig;
use std::time::Duration;
use time::macros::{date, datetime};
use time::{OffsetDateTime, Time};

const EVENING: &str = r#"
- id: evening
  triggers:
    - trigger: sun
      event: sunset
      offset: "+00:30:00"
  conditions:
    - condition: sun
      after: sunset
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
"#;

fn at(place: Place) -> PresenceConfig {
    PresenceConfig {
        place: Some(place),
        ..PresenceConfig::default()
    }
}

/// The sunsets of 2021 at Sultanahmet Square, as `astral` has them.
fn sunsets() -> Result<Vec<OffsetDateTime>, TestError> {
    let year = include_str!("../../../cave-home-automation/tests/sun/year.txt");
    let days = year
        .lines()
        .skip_while(|line| !line.starts_with("Istanbul"));
    let days = days.skip(1).take(365);
    let mut date = date!(2021 - 01 - 01);
    let mut sunsets = Vec::new();
    for day in days {
        let seconds: i64 = day.split(' ').nth(3).ok_or("a sunset")?.parse()?;
        sunsets
            .push(date.with_time(Time::MIDNIGHT).assume_utc() + time::Duration::seconds(seconds));
        date = date.next_day().ok_or("a next day")?;
    }
    Ok(sunsets)
}

/// Half an hour after sunset the light in the hall goes on, every day of the
/// year, once.
#[tokio::test]
async fn a_year_of_sunsets() -> TestResult {
    let start = datetime!(2021-01-01 12:00 +3);
    let mut rig = Rig::new((start, "Europe/Istanbul"), at(square()?), EVENING)?;
    let mut times = 0;
    for sunset in sunsets()? {
        let due = sunset + time::Duration::minutes(30);
        // A minute before nothing has happened: what the lamp hears then would
        // have come at the wrong time.
        let left = due - time::Duration::minutes(1) - rig.home.clock().now();
        rig.hands.pass(Duration::try_from(left)?);
        tokio::task::yield_now().await;
        rig.hands.pass(Duration::from_secs(61));
        let (command, moment) = within(rig.asked.recv())
            .await?
            .ok_or("the home has ended")?;
        assert!(matches!(command, Command::TurnOn { .. }));
        let late = moment - due;
        assert!(
            late > time::Duration::seconds(-1) && late < time::Duration::minutes(1),
            "{moment} for {due}"
        );
        times += 1;
        has_run(&rig.home, "evening", times).await?;
        let sun = rig.home.states().get("sun.sun").ok_or("a sun")?;
        assert_eq!(sun.state, "below_horizon", "{moment}");
    }
    assert_eq!(times, 365);
    rig.stop().await
}

/// In the nights in which the clocks are turned the sun rises when it rises.
#[tokio::test]
async fn the_nights_in_which_the_clocks_are_turned() -> TestResult {
    let text = r"
- id: morning
  triggers: { trigger: sun, event: sunrise }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
";
    for (start, sunrise) in [
        (
            datetime!(2021-10-31 1:00 +2),
            datetime!(2021-10-31 6:59:47 +1),
        ),
        (
            datetime!(2021-03-28 1:00 +1),
            datetime!(2021-03-28 6:48:46 +2),
        ),
    ] {
        let berlin = Place::new(52.52, 13.4, 34.0)?;
        let mut rig = Rig::new((start, "Europe/Berlin"), at(berlin), text)?;
        rig.hands.pass(Duration::try_from(sunrise - start)?);
        let (_, moment) = within(rig.asked.recv())
            .await?
            .ok_or("the home has ended")?;
        assert_eq!(moment.offset(), sunrise.offset());
        assert!(
            (moment - sunrise).abs() < time::Duration::minutes(1),
            "{moment}"
        );
        rig.stop().await?;
    }
    Ok(())
}

/// What `sun.sun` says in Istanbul at noon on the first of June. The numbers
/// are those of Home Assistant 2026.5.2 for this second.
#[tokio::test]
async fn the_sun_has_the_attributes_of_home_assistant() -> TestResult {
    let start = datetime!(2021-06-01 0:20:00 UTC);
    let rig = Rig::new((start, "Europe/Istanbul"), at(square()?), "")?;
    assert_eq!(rig.state("sun.sun"), "below_horizon");
    for (name, expected) in [
        ("next_dawn", "2021-06-01T01:59:41.86"),
        ("next_dusk", "2021-06-01T18:04:39.84"),
        ("next_midnight", "2021-06-01T22:02:07+00:00"),
        ("next_noon", "2021-06-01T10:01:53+00:00"),
        ("next_rising", "2021-06-01T02:33:01.78"),
        ("next_setting", "2021-06-01T17:31:14.90"),
    ] {
        let value = rig.attribute("sun.sun", name);
        let value = value.as_str().ok_or(name)?;
        assert!(value.starts_with(expected), "{name}: {value}");
        assert!(value.ends_with("+00:00"), "{name}: {value}");
    }
    let number = |name| rig.attribute("sun.sun", name).as_f64().ok_or(name);
    assert!((number("elevation")? + 19.24).abs() < 0.02);
    assert!((number("azimuth")? - 33.81).abs() < 0.02);
    assert_eq!(rig.attribute("sun.sun", "rising"), true);
    assert_eq!(rig.attribute("sun.sun", "friendly_name"), "Sun");
    // The sun comes up, in a rule as well.
    rig.hands.pass(Duration::from_secs(2 * 3600 + 14 * 60));
    rig.until("sun.sun", "above_horizon").await?;
    rig.stop().await
}

/// Somebody sets the clock back by half a day, and the sun follows.
#[tokio::test]
async fn a_clock_that_is_set_back() -> TestResult {
    let noon = datetime!(2021-06-01 12:00 +3);
    let rig = Rig::new((noon, "Europe/Istanbul"), at(square()?), "")?;
    assert_eq!(rig.state("sun.sun"), "above_horizon");
    rig.hands.set(datetime!(2021-06-01 1:00 +3));
    // The clock is looked at every minute.
    rig.hands.pass(Duration::from_secs(61));
    rig.until("sun.sun", "below_horizon").await?;
    let next = rig.attribute("sun.sun", "next_rising");
    assert!(
        next.as_str()
            .is_some_and(|next| next.starts_with("2021-06-01T02:33"))
    );
    rig.stop().await
}

// SPDX-License-Identifier: Apache-2.0
//! The start and the stop, and settings that make no sense.

use crate::support::{
    Rig, Scratch, Server, TestResult, bins, family, only, reply, state, whole_day,
};
use cave_home_calendar::home::{CalendarConfig, Calendars, CalendarsConfig, Source};
use cave_home_hub::TestClock;
use std::collections::HashMap;
use std::time::Duration;
use time::macros::datetime;

const MORNING: time::OffsetDateTime = datetime!(2027-01-05 6:00 UTC);

#[tokio::test]
async fn settings_that_make_no_sense() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(&TestClock::at(MORNING), "UTC")?;
    let id = |id: &str| CalendarConfig {
        id: id.to_owned(),
        ..family()
    };
    let mut often = bins("https://example.org/bins.ics")?;
    if let Source::Internet { every, .. } = &mut often.source {
        *every = Some(Duration::from_secs(60));
    }
    for (calendars, expected) in [
        (
            vec![id("Our bins")],
            "`Our bins` cannot be the id of a calendar — take small letters, digits and `_`",
        ),
        (
            vec![id("../family")],
            "`../family` cannot be the id of a calendar — take small letters, digits and `_`",
        ),
        (
            vec![family(), family()],
            "two calendars have the id `family`",
        ),
        (
            vec![CalendarConfig {
                name: " ".to_owned(),
                ..family()
            }],
            "a calendar needs a name",
        ),
        (
            vec![often],
            "a calendar cannot be asked for more often than every 15 minutes",
        ),
    ] {
        let started = Calendars::start(CalendarsConfig { calendars }, home.clone()).await;
        let told = started.err().map(|error| error.to_string());
        assert_eq!(told.as_deref(), Some(expected));
    }
    assert!(home.states().all(Some("calendar")).is_empty());
    home.stop().await?;
    Ok(())
}

/// Another start takes over with other settings, and what is not in them any
/// more is gone. A name that a person has given stays.
#[tokio::test]
async fn a_second_start() -> TestResult {
    let scratch = Scratch::new()?;
    std::fs::write(
        scratch.path().join("family.ics"),
        whole_day("20270106", "Paper"),
    )?;
    let away = CalendarConfig {
        id: "away".to_owned(),
        name: "Missing".to_owned(),
        source: Source::File("away.ics".into()),
    };
    let config = CalendarsConfig {
        calendars: vec![family(), away],
    };
    let rig = Rig::new(scratch, (MORNING, "UTC"), config, "[]").await?;
    assert_eq!(rig.state("calendar.family"), "off");
    assert_eq!(
        rig.state("calendar.away"),
        "unavailable",
        "there is no such file"
    );
    rig.home
        .entities()
        .rename("calendar.family", Some("All of us"))?;
    rig.calendars.stop().await;
    rig.calendars.stop().await;
    assert_eq!(rig.state("calendar.family"), "unavailable");
    let again = Calendars::start(only(family()), rig.home.clone()).await?;
    assert_eq!(rig.state("calendar.away"), "none");
    assert_eq!(rig.state("calendar.family"), "off");
    assert_eq!(
        rig.attribute("calendar.family", "friendly_name"),
        "All of us"
    );
    again.stop().await;
    rig.stop().await?;
    Ok(())
}

/// The home stops first, which is the wrong order, and nothing hangs.
#[tokio::test]
async fn a_home_that_stops_first() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(&TestClock::at(MORNING), "UTC")?;
    let calendars = Calendars::start(only(family()), home.clone()).await?;
    home.stop().await?;
    calendars.stop().await;
    let started = Calendars::start(only(family()), home.clone()).await;
    let told = started.err().map(|error| error.to_string());
    assert_eq!(
        told.as_deref(),
        Some("your home does not look after its calendars any more")
    );
    assert_eq!(state(&home, "calendar.family"), "unavailable");
    Ok(())
}

/// Nobody holds the calendars any more: they end by themselves.
#[tokio::test]
async fn calendars_that_are_dropped() -> TestResult {
    let scratch = Scratch::new()?;
    let hands = TestClock::at(MORNING);
    std::fs::write(
        scratch.path().join("family.ics"),
        whole_day("20270106", "Paper"),
    )?;
    let home = scratch.home(&hands, "UTC")?;
    drop(Calendars::start(only(family()), home.clone()).await?);
    crate::support::until(|| {
        home.services()
            .services()
            .get("calendar")
            .is_none_or(HashMap::is_empty)
    })
    .await?;
    assert_eq!(state(&home, "calendar.family"), "off", "as it was shown");
    home.stop().await?;
    Ok(())
}

/// Whoever has taken all calendars out of the home finds nothing of them there.
#[tokio::test]
async fn a_home_that_has_no_calendars_any_more() -> TestResult {
    let scratch = Scratch::new()?;
    std::fs::write(
        scratch.path().join("family.ics"),
        whole_day("20270106", "Paper"),
    )?;
    let server = Server::new(|_| reply("200 OK", "", &whole_day("20270106", "Glass"))).await?;
    let config = CalendarsConfig {
        calendars: vec![family(), bins(&server.address("/"))?],
    };
    let rig = Rig::new(scratch, (MORNING, "UTC"), config, "[]").await?;
    let kept = rig.scratch.path().join("calendars-kept");
    crate::support::until(|| kept.join("bins.json").exists()).await?;
    let home = rig.home.clone();
    rig.calendars.stop().await;
    Calendars::forget(&home).await?;
    assert!(home.states().all(Some("calendar")).is_empty());
    assert_eq!(std::fs::read_dir(&kept)?.count(), 0);
    let own = rig.scratch.path().join("family.ics");
    assert!(own.exists(), "the file of the family is theirs");
    // There is nothing to forget any more.
    Calendars::forget(&home).await?;
    rig.stop().await?;
    Ok(())
}

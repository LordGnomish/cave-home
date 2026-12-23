// SPDX-License-Identifier: Apache-2.0
//! What the home shows of a calendar.

use crate::support::{Rig, TestResult, minutes, text, whole_day};
use serde_json::json;
use std::time::{Duration, Instant};
use time::macros::datetime;

const FAMILY: &str = "calendar.family";

fn day() -> String {
    text(
        "BEGIN:VEVENT
         UID:1
         SUMMARY:Dentist
         LOCATION:Main street 5
         DESCRIPTION:Bring the card\\, please
         DTSTART;TZID=Europe/Berlin:20270105T090000
         DTEND;TZID=Europe/Berlin:20270105T093000
         END:VEVENT
         BEGIN:VEVENT
         UID:2
         SUMMARY:Paper
         DTSTART;VALUE=DATE:20270107
         END:VEVENT",
    )
}

/// Off with the next event, on while it goes on, and off again with the one
/// behind it.
#[tokio::test]
async fn a_day_with_an_appointment() -> TestResult {
    let start = datetime!(2027-01-05 6:00 UTC);
    let rig = Rig::with_file(start, "Europe/Istanbul", &day(), "[]").await?;
    // The home knows this when the start is over.
    assert_eq!(rig.state(FAMILY), "off");
    for (name, expected) in [
        ("message", json!("Dentist")),
        ("all_day", json!(false)),
        ("start_time", json!("2027-01-05 11:00:00")),
        ("end_time", json!("2027-01-05 11:30:00")),
        ("location", json!("Main street 5")),
        ("description", json!("Bring the card, please")),
        ("friendly_name", json!("Family")),
    ] {
        assert_eq!(rig.attribute(FAMILY, name), expected, "{name}");
    }
    rig.hands.pass(minutes(119));
    assert_eq!(rig.state(FAMILY), "off");
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "on", "Dentist").await?;
    rig.hands.pass(minutes(30));
    rig.until(FAMILY, "off", "Paper").await?;
    for (name, expected) in [
        ("all_day", json!(true)),
        ("start_time", json!("2027-01-07 00:00:00")),
        ("end_time", json!("2027-01-08 00:00:00")),
        ("location", json!("")),
        ("description", json!("")),
    ] {
        assert_eq!(rig.attribute(FAMILY, name), expected, "{name}");
    }
    // Midnight in Istanbul, and nowhere else.
    rig.hands.set(datetime!(2027-01-06 20:59 UTC));
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "on", "Paper").await?;
    rig.hands.pass(minutes(24 * 60));
    rig.until(FAMILY, "off", "none").await?;
    assert_eq!(rig.attribute(FAMILY, "start_time"), json!(null));
    rig.stop().await?;
    Ok(())
}

/// Somebody sets the clock, and nobody tells the home. It sees that within a
/// minute.
#[tokio::test]
async fn a_clock_that_is_set() -> TestResult {
    let start = datetime!(2027-01-05 6:00 UTC);
    let rig = Rig::with_file(start, "Europe/Istanbul", &day(), "[]").await?;
    rig.hands.set(datetime!(2027-01-05 8:10 UTC));
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "on", "Dentist").await?;
    rig.hands.set(datetime!(2027-01-05 7:10 UTC));
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "off", "Dentist").await?;
    rig.hands.set(datetime!(2027-01-07 7:10 UTC));
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "on", "Paper").await?;
    rig.stop().await?;
    Ok(())
}

/// The two nights in which clocks are turned. A day has 23 hours then, or 25.
#[tokio::test]
async fn the_nights_in_which_clocks_are_turned() -> TestResult {
    for (start, day, hours) in [
        (datetime!(2027-03-27 23:00 UTC), "20270328", 23),
        (datetime!(2027-10-30 22:00 UTC), "20271031", 25),
    ] {
        let calendar = whole_day(day, "Sunday");
        let before = start - Duration::from_secs(5);
        let rig = Rig::with_file(before, "Europe/Berlin", &calendar, "[]").await?;
        assert_eq!(rig.state(FAMILY), "off");
        tokio::time::sleep(Duration::from_millis(50)).await;
        rig.hands.pass(Duration::from_secs(5));
        // At midnight, and not when it looks at the clock the next time.
        let begun = Instant::now();
        rig.until(FAMILY, "on", "Sunday").await?;
        assert!(begun.elapsed() < Duration::from_secs(40), "a minute later");
        rig.hands.pass(minutes(hours * 60 - 1));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(rig.state(FAMILY), "on", "{day}");
        rig.hands.pass(minutes(1));
        rig.until(FAMILY, "off", "none").await?;
        rig.stop().await?;
    }
    Ok(())
}

/// Somebody writes the file anew, or takes it away for a while, or writes half
/// of it.
#[tokio::test]
async fn a_file_that_changes() -> TestResult {
    let start = datetime!(2027-01-05 6:00 UTC);
    let rig = Rig::with_file(start, "UTC", &whole_day("20270106", "Paper"), "[]").await?;
    let path = rig.scratch.path().join("family.ics");
    let write = |calendar: &str| std::fs::write(&path, calendar);
    rig.until(FAMILY, "off", "Paper").await?;
    write(&whole_day("20270106", "Glass and paper"))?;
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "off", "Glass and paper").await?;
    let whole = whole_day("20270106", "Nothing at all");
    write(&whole[..60])?;
    rig.hands.pass(minutes(1));
    std::fs::remove_file(&path)?;
    for _ in 0..3 {
        rig.hands.pass(minutes(1));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(rig.message(FAMILY), "Glass and paper", "the last good one");
    }
    write(&whole)?;
    rig.hands.pass(minutes(1));
    rig.until(FAMILY, "off", "Nothing at all").await?;
    rig.stop().await?;
    Ok(())
}

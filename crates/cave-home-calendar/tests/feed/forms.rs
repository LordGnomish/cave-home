// SPDX-License-Identifier: Apache-2.0
//! The forms in which calendars write what they say.

use crate::support::{TestResult, calendar, clock, line, shown, text};
use cave_home_calendar::feed::{Calendar, Event};
use std::time::Duration;
use time::macros::datetime;

fn one(lines: &str) -> Result<Event, Box<dyn std::error::Error>> {
    let calendar = calendar(&format!("BEGIN:VEVENT\n{lines}\nEND:VEVENT"))?;
    let next = calendar.next(&clock("Europe/Istanbul")?, datetime!(2027-01-01 0:00 UTC));
    Ok(next.ok_or("no event")?)
}

#[test]
fn how_long_an_event_takes() -> TestResult {
    for (lines, expected) in [
        ("DTSTART;VALUE=DATE:20270105", "2027-01-05 2027-01-06 "),
        ("DTSTART:20270105", "2027-01-05 2027-01-06 "),
        // Many write the last day itself.
        ("DTSTART:20270105\nDTEND:20270105", "2027-01-05 2027-01-06 "),
        ("DTSTART:20270105\nDTEND:20270108", "2027-01-05 2027-01-08 "),
        ("DTSTART:20270105\nDURATION:P1W", "2027-01-05 2027-01-12 "),
        ("DTSTART:20270105\nDURATION:PT25H", "2027-01-05 2027-01-07 "),
        (
            "DTSTART:20270105T090000\nDTEND:20270105T101500",
            "2027-01-05T09:00:00+03:00 2027-01-05T10:15:00+03:00 ",
        ),
        (
            "DTSTART:20270105T090000\nDURATION:P1DT1H1M1S",
            "2027-01-05T09:00:00+03:00 2027-01-06T10:01:01+03:00 ",
        ),
        // Without an end, or with one that makes no sense, half an hour.
        (
            "DTSTART:20270105T090000",
            "2027-01-05T09:00:00+03:00 2027-01-05T09:30:00+03:00 ",
        ),
        (
            "DTSTART:20270105T090000\nDTEND:20270105T080000",
            "2027-01-05T09:00:00+03:00 2027-01-05T09:30:00+03:00 ",
        ),
        (
            "DTSTART:20270105T090000\nDURATION:-PT1H",
            "2027-01-05T09:00:00+03:00 2027-01-05T09:30:00+03:00 ",
        ),
        // A flight begins in one zone and ends in another.
        (
            "DTSTART;TZID=Europe/Istanbul:20270105T090000\nDTEND;TZID=Europe/Berlin:20270105T100000",
            "2027-01-05T09:00:00+03:00 2027-01-05T12:00:00+03:00 ",
        ),
        (
            "DTSTART:20270105T235960Z",
            "2027-01-06T02:59:59+03:00 2027-01-06T03:29:59+03:00 ",
        ),
    ] {
        assert_eq!(line(&one(lines)?), expected, "{lines}");
    }
    Ok(())
}

/// Forms that no calendar should have and that some have all the same.
#[test]
fn days_times_and_lengths_that_are_mixed_up() -> TestResult {
    for (lines, expected) in [
        // It begins on a day and ends at a time: that day counts too.
        (
            "DTSTART;VALUE=DATE:20270105\nDTEND;TZID=America/New_York:20270108T235959",
            "2027-01-05 2027-01-09 ",
        ),
        (
            "DTSTART:20270105\nDTEND:20270105T090000Z",
            "2027-01-05 2027-01-06 ",
        ),
        // But not when it has only begun.
        (
            "DTSTART:20270105\nDTEND:20270108T000000",
            "2027-01-05 2027-01-08 ",
        ),
        (
            "DTSTART:20270105\nDTEND:20270105T000000",
            "2027-01-05 2027-01-06 ",
        ),
        // It begins at a time and ends on a day: until that day begins there,
        // and on the same day until that one is over.
        (
            "DTSTART;TZID=Europe/Berlin:20270105T090000\nDTEND;VALUE=DATE:20270107",
            "2027-01-05T11:00:00+03:00 2027-01-07T02:00:00+03:00 ",
        ),
        (
            "DTSTART;TZID=Europe/Berlin:20270105T090000\nDTEND;VALUE=DATE:20270105",
            "2027-01-05T11:00:00+03:00 2027-01-06T02:00:00+03:00 ",
        ),
        // Without the `T` in the middle.
        (
            "DTSTART:20270105T090000\nDURATION:P1H30M",
            "2027-01-05T09:00:00+03:00 2027-01-05T10:30:00+03:00 ",
        ),
        (
            "DTSTART:20270105T090000\nDURATION:P1D2H",
            "2027-01-05T09:00:00+03:00 2027-01-06T11:00:00+03:00 ",
        ),
        // A day is a day, also with a time behind it.
        (
            "DTSTART;VALUE=DATE:20270105T000000",
            "2027-01-05 2027-01-06 ",
        ),
        (
            "DTSTART;VALUE=date:20270105T090000Z\nDTEND;VALUE=DATE:20270107T000000",
            "2027-01-05 2027-01-07 ",
        ),
        (
            "DTSTART:20270104\nRRULE:FREQ=DAILY\nEXDATE;VALUE=DATE:20270104T000000",
            "2027-01-05 2027-01-06 ",
        ),
    ] {
        assert_eq!(line(&one(lines)?), expected, "{lines}");
    }
    for wrong in ["P1HT1M", "P1H1D", "PT1D", "P1M1H1D", "PT"] {
        let event = format!("BEGIN:VEVENT\nDTSTART:20270105T090000\nDURATION:{wrong}\nEND:VEVENT");
        let read = Calendar::read(text(&event).as_bytes())?;
        assert_eq!(read.problems.len(), 1, "{wrong}");
    }
    Ok(())
}

/// A long line goes on in the next one, which begins with a space or a tab, and
/// can be broken in the middle of a letter.
#[test]
fn lines_that_go_on() -> TestResult {
    let mut bytes =
        b"\xef\xbb\xbfBEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTA\r\n RT:2027\r\n\t0105\r\n".to_vec();
    let name = "SUMMARY:Çöp günü 🗑 燃えるゴミ يوم القمامة";
    for byte in name.bytes() {
        bytes.push(byte);
        bytes.extend_from_slice(b"\r\n ");
    }
    bytes.extend_from_slice(b"\r\n\r\nEND:VEVENT\nEND:VCALENDAR");
    let read = Calendar::read(&bytes)?;
    assert!(read.problems.is_empty(), "{:?}", read.problems);
    let next = read
        .calendar
        .next(&clock("UTC")?, datetime!(2027-01-01 0:00 UTC));
    let next = next.ok_or("no event")?;
    assert_eq!(next.summary(), "Çöp günü 🗑 燃えるゴミ يوم القمامة");
    Ok(())
}

#[test]
fn texts() -> TestResult {
    let event = one(r#"DTSTART;X-NOTE="a:b;c";VALUE=DATE:20270105
SUMMARY;LANGUAGE=en:Bins\, paper\; glass: \"both\" \\ C:\x
DESCRIPTION:first\nsecond\Nthird
LOCATION:
UID:1@example.org
BEGIN:VALARM
SUMMARY:not this
DTSTART:20260101
END:VALARM"#)?;
    assert_eq!(event.summary(), r#"Bins, paper; glass: "both" \ C:\x"#);
    assert_eq!(event.description(), Some("first\nsecond\nthird"));
    assert_eq!(event.location(), None);
    assert_eq!(event.uid(), Some("1@example.org"));
    assert_eq!((event.rrule(), event.recurrence_id()), (None, None));
    let event = one("dtstart:20261229\nrrule:freq=weekly;byday=tu\nEXDATE:20261229")?;
    assert_eq!(event.rrule(), Some("freq=weekly;byday=tu"));
    assert_eq!(event.recurrence_id(), Some("20270105"));
    Ok(())
}

/// The name of a calendar and how often it wants to be read, the way of RFC
/// 7986 and the older one.
#[test]
fn what_a_calendar_says_about_itself() -> TestResult {
    let about = |lines: &str| -> Result<_, Box<dyn std::error::Error>> {
        let calendar = Calendar::read(text(lines).as_bytes())?.calendar;
        Ok((calendar.name().map(str::to_owned), calendar.refresh()))
    };
    let family = Some("Family, all".to_owned());
    let hours = |hours: u64| Some(Duration::from_secs(hours * 3600));
    assert_eq!(
        about("NAME:Family\\, all\nX-WR-CALNAME:x\nREFRESH-INTERVAL;VALUE=DURATION:P1D")?,
        (family.clone(), hours(24))
    );
    assert_eq!(
        about("X-WR-CALNAME:Family\\, all\nX-PUBLISHED-TTL:PT12H")?,
        (family, hours(12))
    );
    assert_eq!(about("NAME: \nREFRESH-INTERVAL:-P1D")?, (None, None));
    assert_eq!(about("VERSION:2.0")?, (None, None));
    let shown = format!(
        "{:?}",
        calendar("BEGIN:VEVENT\nSUMMARY:Doctor\nDTSTART:20270105\nEND:VEVENT")?
    );
    assert_eq!(shown, "Calendar { events: 1, .. }");
    Ok(())
}

/// What belongs to a time, and how many there are at most.
#[test]
fn events_between_two_moments() -> TestResult {
    let calendar = calendar(
        "BEGIN:VEVENT
         SUMMARY:long
         DTSTART:20270101
         DTEND:20270110
         END:VEVENT
         BEGIN:VEVENT
         SUMMARY:short
         DTSTART:20270105T090000Z
         DTEND:20270105T100000Z
         END:VEVENT",
    )?;
    let names = |from, to| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let found = shown(&calendar, "UTC", from, to)?;
        Ok(found
            .iter()
            .filter_map(|line| Some(line.rsplit_once(' ')?.1.to_owned()))
            .collect())
    };
    let ten = datetime!(2027-01-05 10:00 UTC);
    let nine = datetime!(2027-01-05 9:00 UTC);
    assert_eq!(names(nine, ten)?, ["long", "short"]);
    assert_eq!(
        names(ten, ten + Duration::from_secs(60))?,
        ["long"],
        "it ends at ten"
    );
    assert_eq!(
        names(nine - Duration::from_secs(60), nine)?,
        ["long"],
        "it begins at nine"
    );
    assert_eq!(
        names(
            datetime!(2027-01-10 0:00 UTC),
            datetime!(2028-01-01 0:00 UTC)
        )?,
        [""; 0]
    );
    assert_eq!(
        names(
            nine - Duration::from_secs(60),
            nine + Duration::from_millis(1)
        )?,
        ["long", "short"]
    );
    let clock = clock("UTC")?;
    assert_eq!(calendar.events(&clock, nine, ten, 1).len(), 1);
    // The one that has begun first is the one that is shown.
    let next = |now| {
        calendar
            .next(&clock, now)
            .map(|event| event.summary().to_owned())
    };
    assert_eq!(
        next(datetime!(2026-12-01 0:00 UTC)).as_deref(),
        Some("long")
    );
    assert_eq!(next(nine).as_deref(), Some("long"));
    assert_eq!(next(datetime!(2027-01-10 0:00 UTC)), None);
    Ok(())
}

/// An event that is far away is found, and one every ten years as well.
#[test]
fn the_next_event_is_far_away() -> TestResult {
    let calendar = calendar(
        "BEGIN:VEVENT
         SUMMARY:Passport
         DTSTART:20180301
         RRULE:FREQ=YEARLY;INTERVAL=10
         END:VEVENT",
    )?;
    let next = |now| {
        calendar
            .next(&clock("UTC").ok()?, now)
            .map(|event| event.start_text())
    };
    assert_eq!(
        next(datetime!(2027-01-01 0:00 UTC)).as_deref(),
        Some("2028-03-01")
    );
    assert_eq!(
        next(datetime!(2028-03-02 0:00 UTC)),
        None,
        "in more than five years"
    );
    Ok(())
}

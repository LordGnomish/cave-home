// SPDX-License-Identifier: Apache-2.0
//! One event of a series that is different from the others.

use crate::support::{TestResult, calendar, clock, shown};
use cave_home_calendar::feed::Event;
use time::macros::datetime;

const CHOIR: &str = "BEGIN:VEVENT
    UID:choir
    SUMMARY:Choir
    LOCATION:School
    DTSTART;TZID=Europe/Berlin:20270104T190000
    DTEND;TZID=Europe/Berlin:20270104T203000
    RRULE:FREQ=WEEKLY;COUNT=4
    END:VEVENT\n";

fn january(lines: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let (from, to) = (
        datetime!(2027-01-01 0:00 UTC),
        datetime!(2027-03-01 0:00 UTC),
    );
    shown(&calendar(lines)?, "Europe/Berlin", from, to)
}

fn at(day: u8, from: &str, to: &str, name: &str) -> String {
    format!("2027-01-{day:02}T{from}:00+01:00 2027-01-{day:02}T{to}:00+01:00 {name}")
}

#[test]
fn one_that_is_moved() -> TestResult {
    let moved = "BEGIN:VEVENT
        UID:choir
        SUMMARY:Choir in the church
        RECURRENCE-ID:20270111T180000Z
        DTSTART;TZID=Europe/Berlin:20270113T200000
        DURATION:PT1H
        END:VEVENT\n";
    let expected = [
        at(4, "19:00", "20:30", "Choir"),
        at(13, "20:00", "21:00", "Choir in the church"),
        at(18, "19:00", "20:30", "Choir"),
        at(25, "19:00", "20:30", "Choir"),
    ];
    // The change can come first as well.
    assert_eq!(january(&format!("{CHOIR}{moved}"))?, expected);
    assert_eq!(january(&format!("{moved}{CHOIR}"))?, expected);
    // It stands for itself when the file has nothing else.
    assert_eq!(january(moved)?, [expected[1].clone()]);
    Ok(())
}

/// The later of two changes counts, wherever it stands.
#[test]
fn one_that_is_moved_twice() -> TestResult {
    let change = |sequence: u8, day: u8| {
        format!(
            "BEGIN:VEVENT\nUID:choir\nSEQUENCE:{sequence}\nSUMMARY:Moved\n\
             RECURRENCE-ID;TZID=Europe/Berlin:20270111T190000\n\
             DTSTART;TZID=Europe/Berlin:202701{day:02}T190000\nDURATION:PT1H\nEND:VEVENT\n"
        )
    };
    let found = january(&format!("{CHOIR}{}{}", change(2, 14), change(1, 13)))?;
    assert_eq!(found.len(), 4, "{found:?}");
    assert_eq!(found[1], at(14, "19:00", "20:00", "Moved"));
    Ok(())
}

/// Nobody has to put out a bin that is not collected.
#[test]
fn what_is_cancelled_is_not_there() -> TestResult {
    let one = "BEGIN:VEVENT
        UID:choir
        RECURRENCE-ID;TZID=Europe/Berlin:20270111T190000
        DTSTART;TZID=Europe/Berlin:20270111T190000
        STATUS:CANCELLED
        END:VEVENT\n";
    let all = [4, 18, 25].map(|day| at(day, "19:00", "20:30", "Choir"));
    assert_eq!(january(&format!("{CHOIR}{one}"))?, all);
    let whole = CHOIR.replace("SUMMARY", "STATUS:cancelled\nSUMMARY");
    assert_eq!(january(&whole)?, [""; 0]);
    let tentative = CHOIR.replace("SUMMARY", "STATUS:TENTATIVE\nSUMMARY");
    assert_eq!(january(&tentative)?.len(), 4);
    Ok(())
}

/// A change of one and of all behind it.
#[test]
fn from_one_on() -> TestResult {
    let change = "BEGIN:VEVENT
        UID:choir
        SUMMARY:Choir
        RECURRENCE-ID;RANGE=THISANDFUTURE;TZID=Europe/Berlin:20270111T190000
        DTSTART;TZID=Europe/Berlin:20270112T200000
        DTEND;TZID=Europe/Berlin:20270112T210000
        END:VEVENT\n";
    let expected = [
        at(4, "19:00", "20:30", "Choir"),
        at(12, "20:00", "21:00", "Choir"),
        at(19, "20:00", "21:00", "Choir"),
        at(26, "20:00", "21:00", "Choir"),
    ];
    assert_eq!(january(&format!("{CHOIR}{change}"))?, expected);
    // Each of them still says which one it was.
    let changed = calendar(&format!("{CHOIR}{change}"))?;
    let (from, to) = (
        datetime!(2027-01-05 0:00 UTC),
        datetime!(2027-03-01 0:00 UTC),
    );
    let events = changed.events(&clock("UTC")?, from, to, 10);
    let ids: Vec<_> = events.iter().filter_map(Event::recurrence_id).collect();
    assert_eq!(
        ids,
        ["20270111T190000", "20270118T190000", "20270125T190000"]
    );
    let ends = change.replace("SUMMARY:Choir", "STATUS:CANCELLED");
    assert_eq!(january(&format!("{CHOIR}{ends}"))?, expected[..1]);
    Ok(())
}

/// Collections of the bins are often one event for each day, all with the same
/// name for the program. None of them is lost.
#[test]
fn many_events_with_one_uid() -> TestResult {
    let day = |day: u8| {
        format!(
            "BEGIN:VEVENT\nUID:bins\nSUMMARY:Paper\nDTSTART;VALUE=DATE:202701{day:02}\nEND:VEVENT\n"
        )
    };
    let found = january(&format!("{}{}{}", day(5), day(19), day(12)))?;
    assert_eq!(
        found,
        [
            "2027-01-05 2027-01-06 Paper",
            "2027-01-12 2027-01-13 Paper",
            "2027-01-19 2027-01-20 Paper"
        ]
    );
    Ok(())
}

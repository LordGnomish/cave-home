// SPDX-License-Identifier: Apache-2.0
//! Calendars that somebody has written wrongly, and texts that are none.

use crate::support::{TestResult, clock, line, text};
use cave_home_calendar::feed::{Calendar, MAX_BYTES, What};
use time::macros::datetime;

/// What is told about the calendar with `lines` in it, and the names of the
/// events that count all the same.
fn told(lines: &str) -> Result<(Vec<String>, Vec<String>), Box<dyn std::error::Error>> {
    let read = Calendar::read(text(lines).as_bytes())?;
    let problems = read.problems.iter().map(ToString::to_string).collect();
    let (from, to) = (
        datetime!(2027-01-01 0:00 UTC),
        datetime!(2028-01-01 0:00 UTC),
    );
    let events = read.calendar.events(&clock("UTC")?, from, to, 100);
    let names = events.iter().map(|event| event.summary().to_owned());
    Ok((problems, names.collect()))
}

/// One wrong event does not take the others out of the home.
#[test]
fn an_event_that_is_wrong_is_left_out() -> TestResult {
    for (wrong, expected) in [
        (
            "SUMMARY:x",
            "line 5: the event that begins here does not say when, and is left out",
        ),
        (
            "DTSTART:20270230",
            "line 6: `20270230` is no day and no time, and the event is left out",
        ),
        (
            "DTSTART:tomorrow",
            "line 6: `tomorrow` is no day and no time, and the event is left out",
        ),
        (
            "DTSTART:20270105T250000",
            "line 6: `20270105T250000` is no day and no time, and the event is left out",
        ),
        (
            "DTSTART:20270105T0900",
            "line 6: `20270105T0900` is no day and no time, and the event is left out",
        ),
        (
            "DTSTART:20270105\nDTEND:20270105T090000",
            "line 7: the event begins on a day and ends at a time, or the other way round, and is \
             left out",
        ),
        (
            "DTSTART:20270105\nDURATION:two days",
            "line 7: `two days` does not say how long the event takes, and the event is left out",
        ),
        (
            "DTSTART:20270105\nRRULE:FREQ=FORTNIGHTLY",
            "line 7: `FREQ=FORTNIGHTLY` does not say how the event repeats, and the event is left \
             out",
        ),
        (
            "DTSTART:20270105\nRRULE:BYDAY=MO",
            "line 7: `BYDAY=MO` does not say how the event repeats, and the event is left out",
        ),
        (
            "DTSTART:20270105\nRRULE:FREQ=WEEKLY;BYDAY=MO,8TU,MONDAY",
            "line 7: `BYDAY=MO,8TU,MONDAY` does not say how the event repeats, and the event is \
             left out",
        ),
        (
            "DTSTART:20270105\nRRULE:FREQ=DAILY;BYMOON=1",
            "line 7: `BYMOON=1` does not say how the event repeats, and the event is left out",
        ),
    ] {
        let lines = format!(
            "BEGIN:VEVENT\nDTSTART:20270601\nSUMMARY:right\nBEGIN:VEVENT\n{wrong}\nEND:VEVENT\n\
             END:VEVENT"
        );
        let (problems, names) = told(&lines)?;
        assert_eq!(problems, [expected], "{wrong}");
        assert_eq!(names, ["right"], "{wrong}");
    }
    Ok(())
}

/// For these the event still counts.
#[test]
fn what_is_left_out_of_an_event() -> TestResult {
    let event = "BEGIN:VEVENT\nSUMMARY:right\nDTSTART:20270105T090000";
    for (wrong, expected) in [
        (
            "EXDATE:20270106T090000,never",
            "line 5: `never` is no day and no time, and is left out",
        ),
        (
            "RDATE:20270106T090000/x",
            "line 5: `20270106T090000/x` is no day and no time, and is left out",
        ),
        (
            "nonsense",
            "line 5: this line is no line of a calendar, and is left out",
        ),
        (
            "END:VALARM",
            "line 5: something ends here that has not begun",
        ),
        (
            "X-NOTE:1\nDTEND;TZID=Mars/Olympus:20270105T100000",
            "line 6: nobody knows the time zone `Mars/Olympus`, and its times are taken for those \
             of your home",
        ),
    ] {
        let (problems, names) = told(&format!("{event}\n{wrong}\nEND:VEVENT"))?;
        assert_eq!(problems, [expected], "{wrong}");
        assert_eq!(names, ["right"], "{wrong}");
    }
    Ok(())
}

/// In the order of the lines, whatever they are about.
#[test]
fn problems_are_told_by_line() -> TestResult {
    let (problems, _) = told("BEGIN:VEVENT\nEND:VEVENT\nnonsense\nEND:VALARM")?;
    let lines: Vec<&str> = problems
        .iter()
        .filter_map(|told| told.split(':').next())
        .collect();
    assert_eq!(lines, ["line 2", "line 4", "line 5"]);
    Ok(())
}

/// Letters of an older file are not guessed.
#[test]
fn letters_that_cannot_be_read() -> TestResult {
    let mut bytes = b"BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20270105\nSUMMARY:M\xfcll\n".to_vec();
    bytes.extend_from_slice(b"END:VEVENT\nEND:VCALENDAR\n");
    let read = Calendar::read(&bytes)?;
    let problems: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        problems,
        ["line 4: some letters cannot be read — save the calendar as UTF-8"]
    );
    let next = read
        .calendar
        .next(&clock("UTC")?, datetime!(2027-01-01 0:00 UTC));
    assert_eq!(
        next.as_ref().map(line).as_deref(),
        Some("2027-01-05 2027-01-06 M\u{fffd}ll")
    );
    Ok(())
}

/// Half a calendar would take the events of the other half out of the home,
/// and the page of a sign-in has none.
#[test]
fn a_text_that_is_no_calendar() {
    let whole = text("BEGIN:VEVENT\nDTSTART:20270105\nEND:VEVENT");
    let half = "the calendar stops here in the middle — its last line has to be `END:VCALENDAR`";
    let none = "line 1: this is no calendar — one begins with `BEGIN:VCALENDAR`".to_owned();
    for (bytes, expected) in [
        (
            whole.replace("END:VCALENDAR", ""),
            format!("line 4: {half}"),
        ),
        (whole[..40].to_owned(), format!("line 3: {half}")),
        (String::new(), none.clone()),
        (
            "<!DOCTYPE html>\n<html>Sign in: here</html>".to_owned(),
            none.clone(),
        ),
        ("BEGIN:VCARD\nFN:Ayşe\nEND:VCARD".to_owned(), none.clone()),
        ("SUMMARY:x\nBEGIN:VCALENDAR\nEND:VCALENDAR".to_owned(), none),
    ] {
        let told = Calendar::read(bytes.as_bytes()).map(|_| ());
        assert_eq!(
            told.map_err(|told| told.to_string()),
            Err(expected),
            "{bytes}"
        );
    }
    let long = vec![b'x'; MAX_BYTES + 1];
    let told = Calendar::read(&long).map(|_| ()).map_err(|told| told.what);
    assert_eq!(told, Err(What::TooLong));
}

/// What is told is short, however long the line is, and does not begin a line
/// of its own in the log.
#[test]
fn what_is_told_is_short() -> TestResult {
    let long = format!("DTSTART:\u{1b}[31m{}", "9".repeat(5000));
    let (problems, _) = told(&format!("BEGIN:VEVENT\n{long}\nEND:VEVENT"))?;
    let told = problems.concat();
    assert!(told.len() < 200 && !told.contains('\u{1b}'), "{told:?}");
    let many = "BEGIN:VEVENT\nEND:VEVENT\n".repeat(5000);
    assert_eq!(told_count(&many)?, 100);
    Ok(())
}

fn told_count(lines: &str) -> Result<usize, Box<dyn std::error::Error>> {
    Ok(Calendar::read(text(lines).as_bytes())?.problems.len())
}

/// A calendar with some letters changed, left out or doubled is read or
/// refused, and what comes of it is asked for, in a short time.
#[test]
fn any_text() -> TestResult {
    let whole = include_str!("calendars.txt");
    let calendars: Vec<&str> = whole.split("\n\n").take(60).collect();
    let clock = clock("Europe/Berlin")?;
    let mut number: u64 = 7;
    let mut random = |below: usize| {
        number = number
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963);
        usize::try_from(number >> 33).unwrap_or(0) % below.max(1)
    };
    let pieces = [
        "9",
        "-",
        ";",
        ":",
        "=",
        ",",
        "T",
        "Z",
        "\n",
        "\r\n ",
        "\"",
        "FREQ=SECONDLY",
        "99999999",
        "BYSETPOS=-1",
        "INTERVAL=4294967295",
        "COUNT=4294967295",
        "BYMONTHDAY=31;BYMONTH=2",
        "99991231T235959",
        "00010101",
        "P99999999999W",
        "BEGIN:VTIMEZONE\n",
        "\u{feff}",
        "é",
    ];
    for calendar in calendars {
        for _ in 0..20 {
            let mut bytes = calendar.as_bytes().to_vec();
            for _ in 0..=random(4) {
                let place = random(bytes.len());
                let to = (place + random(12)).min(bytes.len());
                let piece = pieces[random(pieces.len())].bytes();
                bytes.splice(place..to, piece);
            }
            let Ok(read) = Calendar::read(&bytes) else {
                continue;
            };
            let now = datetime!(2026-10-20 0:00 UTC);
            let _ = read.calendar.next(&clock, now);
            let _ = read
                .calendar
                .events(&clock, now, datetime!(2026-12-01 0:00 UTC), 100);
        }
    }
    Ok(())
}

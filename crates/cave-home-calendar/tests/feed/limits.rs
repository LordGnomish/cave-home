// SPDX-License-Identifier: Apache-2.0
//! Calendars that say more than a home can follow. What can be used of them is
//! there, and what is left out is told.

use crate::support::{TestResult, calendar, clock, line, text};
use cave_home_calendar::feed::Calendar;
use std::fmt::Write as _;
use time::macros::datetime;

const NOW: time::OffsetDateTime = datetime!(2027-01-05 0:00 UTC);

fn list(last: u32) -> String {
    let numbers: Vec<String> = (0..=last).map(|number| number.to_string()).collect();
    numbers.join(",")
}

/// Every second of a day.
fn every_second() -> String {
    let (hours, others) = (list(23), list(59));
    format!("BYHOUR={hours};BYMINUTE={others};BYSECOND={others}")
}

fn problems(text: &str) -> Result<Vec<String>, String> {
    let read = Calendar::read(text.as_bytes()).map_err(|problem| problem.to_string())?;
    Ok(read.problems.iter().map(ToString::to_string).collect())
}

/// The times on a day count as well as the days.
#[test]
fn a_rule_for_every_second() -> TestResult {
    let clock = clock("UTC")?;
    // The first event of the coming days is all that the last question is about.
    for (often, year, is_found) in [
        ("YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU", 2027, false),
        ("MONTHLY;BYDAY=MO,TU,WE,TH,FR,SA,SU", 2027, false),
        ("DAILY", 2026, true),
        ("DAILY;COUNT=4294967295", 2026, false),
        ("HOURLY", 2026, true),
        ("HOURLY;COUNT=4294967295", 2026, false),
    ] {
        let rule = format!("RRULE:FREQ={often};{}", every_second());
        let odd = format!("BEGIN:VEVENT\nDTSTART:{year}0101T000000\n{rule}\nEND:VEVENT\n");
        let good = "BEGIN:VEVENT\nSUMMARY:good\nDTSTART:20270105\nEND:VEVENT";
        let calendar = calendar(&format!("{odd}{good}"))?;
        let to = datetime!(2027-06-01 0:00 UTC);
        let events = calendar.events(&clock, NOW, to, 10_000_000);
        assert!(events.len() < 500_000, "{often}: {}", events.len());
        assert!(
            events.iter().any(|event| event.summary() == "good"),
            "{often}"
        );
        assert_eq!(calendar.is_complete(&clock, NOW), is_found, "{often}");
    }
    Ok(())
}

/// Some times on each day are what people have, and none is left out.
#[test]
fn a_rule_for_some_times_of_a_day() -> TestResult {
    let clock = clock("UTC")?;
    let rule = "RRULE:FREQ=DAILY;BYHOUR=8,12,18,22;BYMINUTE=0,30";
    let event = format!("BEGIN:VEVENT\nDTSTART:19700101T080000\n{rule}\nEND:VEVENT");
    let calendar = calendar(&event)?;
    assert!(calendar.is_complete(&clock, NOW));
    let to = datetime!(2028-01-05 0:00 UTC);
    assert_eq!(calendar.events(&clock, NOW, to, 10_000).len(), 365 * 8);
    Ok(())
}

/// The same day a thousand times in a list is one day.
#[test]
fn a_list_that_repeats_itself() -> TestResult {
    let days = "1,".repeat(200_000) + "5";
    let weekly = "MO,".repeat(200_000) + "TU";
    let event = format!(
        "BEGIN:VEVENT\nSUMMARY:a\nDTSTART:20000101\nRRULE:FREQ=DAILY;BYMONTHDAY={days}\nEND:VEVENT\n\
         BEGIN:VEVENT\nSUMMARY:b\nDTSTART:20000101\nRRULE:FREQ=DAILY;BYDAY={weekly}\nEND:VEVENT"
    );
    let calendar = calendar(&event)?;
    let events = calendar.events(&clock("UTC")?, NOW, datetime!(2027-01-06 0:00 UTC), 10);
    let shown: Vec<String> = events.iter().map(line).collect();
    assert_eq!(
        shown,
        ["2027-01-05 2027-01-06 a", "2027-01-05 2027-01-06 b"]
    );
    Ok(())
}

/// `series` rows of events and `changes`, all with one name for the program.
fn many(series: usize, changes: usize) -> String {
    let mut all = String::new();
    for _ in 0..series {
        all += "BEGIN:VEVENT\nUID:a\nSUMMARY:row\nDTSTART:20270101\nRRULE:FREQ=DAILY\nEND:VEVENT\n";
    }
    for _ in 0..changes {
        all += "BEGIN:VEVENT\nUID:a\nSUMMARY:other\nDTSTART:20270105\nRECURRENCE-ID:20270105\n\
                END:VEVENT\n";
    }
    text(&all)
}

#[test]
fn changes_of_many_rows() -> TestResult {
    assert_eq!(problems(&many(3, 1000))?, [""; 0]);
    // One row can have as many as there are.
    assert_eq!(problems(&many(1, 9000))?, [""; 0]);
    assert_eq!(
        problems(&many(1000, 1000))?,
        [
            "line 6002: more events have the same `UID` than your home can follow, and what this \
             one and others change about them is left out"
        ]
    );
    Ok(())
}

/// A description of a time zone with `parts` of `lines`.
fn zone(name: &str, parts: usize, lines: &str) -> String {
    let part = format!(
        "BEGIN:STANDARD\nDTSTART:19000101T000000\nTZOFFSETFROM:+0200\nTZOFFSETTO:+0100\n{lines}\n\
         END:STANDARD\n"
    );
    format!(
        "BEGIN:VTIMEZONE\nTZID:{name}\n{}END:VTIMEZONE\n",
        part.repeat(parts)
    )
}

#[test]
fn a_time_zone_that_is_always_turned() -> TestResult {
    let told = "line 2: the clocks of this time zone are turned more often than your home can \
                follow, and what is described here is left out";
    for zones in [
        zone("a", 1, "RRULE:FREQ=DAILY"),
        zone("a", 5000, "RRULE:FREQ=DAILY"),
        zone("a", 5000, "X-A:1"),
        zone("a", 1, &format!("RRULE:FREQ=YEARLY;{}", every_second())),
        zone(
            "a",
            1,
            &format!("RRULE:FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR;{}", every_second()),
        ),
    ] {
        assert_eq!(problems(&text(&zones))?, [told]);
    }
    // Zones as people have them, and many of them.
    let usual = (0..40).map(|number| {
        let march = "RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3";
        zone(&format!("a{number}"), 2, march)
    });
    assert_eq!(problems(&text(&usual.collect::<String>()))?, [""; 0]);
    Ok(())
}

/// What is in each other, and lines that there are too many of.
#[test]
fn a_calendar_with_too_much_in_it() -> TestResult {
    let inside = |count: usize| {
        let (begins, ends) = ("BEGIN:A\n".repeat(count), "END:A\n".repeat(count));
        problems(&text(&format!("{begins}{ends}")))
    };
    assert_eq!(inside(10)?, [""; 0]);
    assert_eq!(
        inside(40),
        Err("line 17: too many parts of this calendar are inside each other".to_owned())
    );
    let lines = |count: usize| problems(&text(&"A:\n".repeat(count)));
    assert_eq!(lines(400_000)?, [""; 0]);
    assert_eq!(
        lines(600_000),
        Err("line 500001: the calendar has more lines than your home can follow".to_owned())
    );
    // Empty ones are none.
    assert_eq!(problems(&text(&"\n".repeat(900_000)))?, [""; 0]);
    Ok(())
}

/// A name that is longer than any other is the name of no time zone.
#[test]
fn a_long_name_of_a_time_zone() -> TestResult {
    for (before, is_known) in [(10, true), (300, false)] {
        let name = format!("{}/Europe/Berlin", "/a".repeat(before));
        let event = format!("BEGIN:VEVENT\nDTSTART;TZID={name}:20270105T090000\nEND:VEVENT");
        assert_eq!(problems(&text(&event))?.is_empty(), is_known, "{before}");
    }
    Ok(())
}

/// Nobody reads a thousand parameters of one line, and the first ones count.
#[test]
fn a_line_with_many_parameters() -> TestResult {
    let mut start = "DTSTART;TZID=Asia/Tokyo".to_owned();
    for number in 0..1000 {
        write!(start, ";X-A{number}=1")?;
    }
    let calendar = calendar(&format!(
        "BEGIN:VEVENT\n{start}:20270105T090000\nEND:VEVENT"
    ))?;
    let next = calendar.next(&clock("UTC")?, NOW).ok_or("nothing")?;
    assert_eq!(next.start_text(), "2027-01-05T00:00:00+00:00");
    Ok(())
}

/// Days that are listed one by one have a limit for the whole calendar.
#[test]
fn lists_of_days() -> TestResult {
    let event = |count: usize| {
        let days = "20270105,".repeat(count) + "20270106";
        format!("BEGIN:VEVENT\nSUMMARY:a\nDTSTART:20270104\nRDATE:{days}\nEND:VEVENT\n")
    };
    assert_eq!(problems(&text(&event(50_000)))?, [""; 0]);
    let read = Calendar::read(text(&(event(90_000) + &event(90_000) + &event(5))).as_bytes())?;
    let told: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        told,
        [
            "line 10: the calendar lists more days than your home can follow, and the rest of them \
             is left out"
        ]
    );
    let to = datetime!(2027-02-01 0:00 UTC);
    let events = read.calendar.events(&clock("UTC")?, NOW, to, 100);
    assert!(
        events
            .iter()
            .any(|event| event.start_text() == "2027-01-05")
    );
    Ok(())
}

/// A text that is longer than anybody reads is cut, between two letters.
#[test]
fn long_texts() -> TestResult {
    let long = "\u{e9}".repeat(100_000);
    let event = |text: &str| {
        let lines = format!("SUMMARY:{text}\nDESCRIPTION:{text}\nLOCATION:{text}\nUID:{text}");
        format!("BEGIN:VEVENT\nDTSTART:20270105\n{lines}\nEND:VEVENT\n")
    };
    let read = Calendar::read(text(&event(&long)).as_bytes())?;
    let told: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    let told: Vec<&str> = told.iter().map(String::as_str).collect();
    let cut = "a text in this event is longer than your home keeps, and is cut";
    assert_eq!(told, [format!("line 2: {cut}")]);
    let next = read.calendar.next(&clock("UTC")?, NOW).ok_or("nothing")?;
    for text in [
        Some(next.summary()),
        next.description(),
        next.location(),
        next.uid(),
    ] {
        let text = text.ok_or("no text")?;
        assert!(long.starts_with(text));
        assert!((16_000..=16_384).contains(&text.len()), "{}", text.len());
    }
    let short = "a".repeat(16_000);
    assert_eq!(problems(&text(&event(&short)))?, [""; 0]);
    Ok(())
}

/// All zones of a calendar together turn their clocks only so often, and one that
/// is described again and again is one.
#[test]
fn many_time_zones() -> TestResult {
    let march = "RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3";
    assert_eq!(problems(&text(&zone("a", 2, march).repeat(300)))?, [""; 0]);
    let daily = "RRULE:FREQ=DAILY;COUNT=1000";
    let many: String = (0..200).map(|n| zone(&format!("a{n}"), 1, daily)).collect();
    let told = problems(&text(&many))?;
    assert!((50..=100).contains(&told.len()), "{}", told.len());
    assert!(
        told.iter().all(|line| line.contains("turned more often")),
        "{told:?}"
    );
    Ok(())
}

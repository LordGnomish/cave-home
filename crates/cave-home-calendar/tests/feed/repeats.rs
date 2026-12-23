// SPDX-License-Identifier: Apache-2.0
//! Rules by which events repeat, against python-dateutil.

use crate::support::{TestResult, calendar, clock, shown};
use cave_home_calendar::feed::Event;
use jiff::civil::DateTime;
use time::OffsetDateTime;
use time::macros::datetime;

fn moment(text: &str) -> Result<OffsetDateTime, Box<dyn std::error::Error>> {
    let shown: DateTime = text.parse()?;
    let moment = jiff::tz::TimeZone::UTC.to_timestamp(shown)?;
    Ok(OffsetDateTime::from_unix_timestamp(moment.as_second())?)
}

/// 700 rules that a row of random numbers has made. `CAVE_HOME_REPEATS` names
/// a longer file of `tests/tools/repeats.py`.
#[test]
fn hundreds_of_rules() -> TestResult {
    let more = std::env::var_os("CAVE_HOME_REPEATS");
    let text = match more {
        Some(path) => std::fs::read_to_string(path)?,
        None => include_str!("repeats.txt").to_owned(),
    };
    let clock = clock("UTC")?;
    let mut wrong = Vec::new();
    let mut count = 0;
    for line in text.lines() {
        let mut words = line.split(' ');
        let mut word = || words.next().ok_or("too short");
        let (start, rule, since) = (word()?, word()?, word()?);
        let expected: Vec<&str> = words.collect();
        let event = format!("BEGIN:VEVENT\nDTSTART:{start}\nRRULE:{rule}\nEND:VEVENT");
        let calendar = calendar(&event)?;
        let is_short = ["HOURLY", "MINUTELY", "SECONDLY"];
        let days = if is_short.iter().any(|word| rule.contains(word)) {
            5
        } else {
            5 * 366
        };
        let since = moment(since)?;
        let to = since + time::Duration::days(days) + time::Duration::SECOND;
        // The events are half an hour long, and one may be in the middle.
        let events = calendar.events(&clock, since, to, 8 + 1800);
        let found: Vec<String> = events
            .iter()
            .filter(|event| event.start >= since)
            .take(8)
            .map(|event| event.start_text()[..19].replace(['-', ':'], ""))
            .collect();
        count += 1;
        if found != expected {
            wrong.push(format!("{line}\n  found {}", found.join(" ")));
        }
    }
    assert!(count >= 700, "{count}");
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    Ok(())
}

/// The 31st is not the 28th in February.
#[test]
fn a_month_without_the_day_is_left_out() -> TestResult {
    let calendar = calendar(
        "BEGIN:VEVENT
         SUMMARY:Rent
         DTSTART;VALUE=DATE:20270131
         RRULE:FREQ=MONTHLY
         END:VEVENT",
    )?;
    let from = datetime!(2027-01-01 0:00 UTC);
    assert_eq!(
        shown(&calendar, "UTC", from, datetime!(2027-06-01 0:00 UTC))?,
        [
            "2027-01-31 2027-02-01 Rent",
            "2027-03-31 2027-04-01 Rent",
            "2027-05-31 2027-06-01 Rent"
        ]
    );
    Ok(())
}

/// The last start of a rule, in each of its forms.
#[test]
fn the_end_of_a_rule() -> TestResult {
    for (start, until, count) in [
        // The day itself counts.
        ("DTSTART;VALUE=DATE:20270105", "20270107", 3),
        ("DTSTART;VALUE=DATE:20270105", "20270107T000000Z", 3),
        ("DTSTART;VALUE=DATE:20270105", "20270106T235959Z", 2),
        ("DTSTART:20270105T090000", "20270107", 3),
        ("DTSTART:20270105T090000", "20270107T090000", 3),
        ("DTSTART:20270105T090000", "20270107T085959", 2),
        // Nine in Istanbul is six in Greenwich.
        ("DTSTART:20270105T090000", "20270107T060000Z", 3),
        ("DTSTART:20270105T090000", "20270107T055959Z", 2),
        (
            "DTSTART;TZID=Asia/Tokyo:20270105T090000",
            "20270107T000000Z",
            3,
        ),
        (
            "DTSTART;TZID=Asia/Tokyo:20270105T090000",
            "20270106T235959Z",
            2,
        ),
        ("DTSTART:20270105T090000Z", "20270107T090000Z", 3),
    ] {
        let calendar = calendar(&format!(
            "BEGIN:VEVENT\n{start}\nRRULE:FREQ=DAILY;UNTIL={until}\nEND:VEVENT"
        ))?;
        let from = datetime!(2027-01-01 0:00 UTC);
        let found = shown(
            &calendar,
            "Europe/Istanbul",
            from,
            datetime!(2027-02-01 0:00 UTC),
        )?;
        assert_eq!(found.len(), count, "{start} {until}: {found:?}");
    }
    Ok(())
}

/// More days, and some that are left out.
#[test]
fn days_besides_the_rule() -> TestResult {
    let text = "BEGIN:VEVENT
        SUMMARY:Paper
        DTSTART;VALUE=DATE:20270105
        RRULE:FREQ=WEEKLY;COUNT=4
        EXDATE;VALUE=DATE:20270112,20270119
        RDATE;VALUE=DATE:20270113,20270126
        RDATE;VALUE=DATE:20270121
        END:VEVENT";
    let (from, to) = (
        datetime!(2027-01-01 0:00 UTC),
        datetime!(2027-03-01 0:00 UTC),
    );
    assert_eq!(
        shown(&calendar(text)?, "UTC", from, to)?,
        [
            "2027-01-05 2027-01-06 Paper",
            "2027-01-13 2027-01-14 Paper",
            "2027-01-21 2027-01-22 Paper",
            "2027-01-26 2027-01-27 Paper"
        ]
    );
    // Without a rule the first one counts as well.
    let text = "BEGIN:VEVENT
        SUMMARY:Swim
        DTSTART:20270105T090000Z
        DTEND:20270105T100000Z
        RDATE:20270108T090000Z,20270107T090000Z
        RDATE;VALUE=PERIOD:20270109T090000Z/PT3H,20270110T090000Z/20270110T091500Z
        EXDATE;TZID=Europe/Istanbul:20270108T120000
        END:VEVENT";
    assert_eq!(
        shown(&calendar(text)?, "UTC", from, to)?,
        [
            "2027-01-05T09:00:00+00:00 2027-01-05T10:00:00+00:00 Swim",
            "2027-01-07T09:00:00+00:00 2027-01-07T10:00:00+00:00 Swim",
            "2027-01-09T09:00:00+00:00 2027-01-09T12:00:00+00:00 Swim",
            "2027-01-10T09:00:00+00:00 2027-01-10T09:15:00+00:00 Swim"
        ]
    );
    // A day leaves out what is at some time on it.
    let text = "BEGIN:VEVENT
        DTSTART:20270105T090000
        RRULE:FREQ=DAILY;COUNT=3
        EXDATE;VALUE=DATE:20270106
        END:VEVENT";
    assert_eq!(shown(&calendar(text)?, "UTC", from, to)?.len(), 2);
    Ok(())
}

/// The first starts of a rule, for an event that starts first at `start`.
fn first(start: &str, rule: &str, most: usize) -> Result<String, Box<dyn std::error::Error>> {
    let event = format!("BEGIN:VEVENT\nDTSTART:{start}\nRRULE:{rule}\nEND:VEVENT");
    let since = datetime!(2024-01-01 0:00 UTC);
    let to = datetime!(2030-01-01 0:00 UTC);
    let events = calendar(&event)?.events(&clock("UTC")?, since, to, most);
    let days: Vec<String> = events.iter().map(Event::start_text).collect();
    Ok(days.join(" "))
}

/// What the RFC leaves open, or rules out, and dateutil answers.
#[test]
fn rules_that_leave_something_open() -> TestResult {
    // The first week begins with the first start, a Wednesday.
    assert_eq!(
        first("20270106", "FREQ=WEEKLY;BYDAY=MO,WE,FR;BYSETPOS=1", 3)?,
        "2027-01-06 2027-01-11 2027-01-18"
    );
    // The number says nothing here.
    assert_eq!(
        first("20270104", "FREQ=WEEKLY;BYDAY=2MO", 3)?,
        "2027-01-04 2027-01-11 2027-01-18"
    );
    // The first week of 2025 begins in 2024, and the last one of 2026 ends in
    // 2027.
    assert_eq!(
        first("20240108", "FREQ=YEARLY;BYWEEKNO=1;BYDAY=MO,TU", 4)?,
        "2024-12-30 2024-12-31 2025-12-29 2025-12-30"
    );
    assert_eq!(
        first("20270101", "FREQ=YEARLY;BYWEEKNO=53", 3)?,
        "2027-01-01 2027-01-02 2027-01-03"
    );
    Ok(())
}

/// A calendar that takes longer to read than anybody waits still has the event
/// whose end was not found by then.
#[test]
fn a_rule_whose_end_takes_long_to_find() -> TestResult {
    let long = "BEGIN:VEVENT\nDTSTART:12000101\nRRULE:FREQ=DAILY;COUNT=290000\nEND:VEVENT\n";
    let now = "BEGIN:VEVENT\nSUMMARY:now\nDTSTART:13000101\nRRULE:FREQ=DAILY;COUNT=290000\n\
               END:VEVENT";
    let calendar = calendar(&format!("{}{now}", long.repeat(10)))?;
    let from = datetime!(2027-01-05 0:00 UTC);
    let found = shown(&calendar, "UTC", from, datetime!(2027-01-06 0:00 UTC))?;
    assert_eq!(found, ["2027-01-05 2027-01-06 now"]);
    assert!(calendar.is_complete(&clock("UTC")?, from));
    Ok(())
}

/// A calendar with more odd rules than a home can follow says so, and its other
/// events are there.
#[test]
fn more_than_a_home_can_follow() -> TestResult {
    let odd = "BEGIN:VEVENT\nDTSTART:20200101T000000\n\
               RRULE:FREQ=SECONDLY;BYHOUR=3;BYMINUTE=59;BYSECOND=59;BYSETPOS=2\nEND:VEVENT\n";
    let good = "BEGIN:VEVENT\nSUMMARY:good\nDTSTART:20270105\nEND:VEVENT";
    let calendar = calendar(&format!("{}{good}", odd.repeat(200)))?;
    let now = datetime!(2027-01-04 0:00 UTC);
    assert!(!calendar.is_complete(&clock("UTC")?, now));
    let next = calendar.next(&clock("UTC")?, now);
    assert_eq!(
        next.map(|event| event.summary().to_owned()).as_deref(),
        Some("good")
    );
    Ok(())
}

/// Every half hour between three and four, by a rule for minutes, is followed as
/// far as one for days.
#[test]
fn a_rule_by_the_minute_in_one_hour() -> TestResult {
    let event = "BEGIN:VEVENT\nDTSTART:20260101T030000\n\
                 RRULE:FREQ=MINUTELY;BYHOUR=3;BYMINUTE=0,30\nEND:VEVENT";
    let calendar = calendar(event)?;
    let (from, to) = (
        datetime!(2027-01-01 0:00 UTC),
        datetime!(2027-05-01 0:00 UTC),
    );
    let events = calendar.events(&clock("UTC")?, from, to, 1000);
    assert_eq!(events.len(), 120 * 2);
    Ok(())
}

/// The hours of a rule say nothing about which part of a whole day is asked for,
/// and two of them do not make two days of it.
#[test]
fn a_whole_day_with_a_rule_by_the_hour() -> TestResult {
    let event = "BEGIN:VEVENT\nSUMMARY:a\nDTSTART:20270101\nRRULE:FREQ=HOURLY;BYHOUR=8,20\n\
                 END:VEVENT";
    let (from, to) = (
        datetime!(2027-01-05 1:00 UTC),
        datetime!(2027-01-05 2:00 UTC),
    );
    let found = shown(&calendar(event)?, "UTC", from, to)?;
    assert_eq!(found, ["2027-01-05 2027-01-06 a"]);
    Ok(())
}

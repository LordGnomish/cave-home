// SPDX-License-Identifier: Apache-2.0
//! Time zones by their names and as calendars describe them, and the nights in
//! which clocks are turned.

use crate::support::{TestResult, calendar, clock, line, shown, text};
use cave_home_calendar::feed::Calendar;
use time::macros::datetime;

/// Berlin as Outlook describes it, under a name of its own.
const DESCRIBED: &str = "BEGIN:VTIMEZONE
    TZID:Our place
    BEGIN:STANDARD
    DTSTART:16011028T030000
    RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10
    TZOFFSETFROM:+0200
    TZOFFSETTO:+0100
    END:STANDARD
    BEGIN:DAYLIGHT
    DTSTART:16010325T020000
    RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3
    TZOFFSETFROM:+0100
    TZOFFSETTO:+0200
    END:DAYLIGHT
    END:VTIMEZONE\n";

fn start(zones: &str, name: &str, time: &str) -> Result<String, Box<dyn std::error::Error>> {
    let calendar = calendar(&format!(
        "{zones}BEGIN:VEVENT\nDTSTART;TZID={name}:{time}\nEND:VEVENT"
    ))?;
    let clock = clock("UTC")?;
    let from = datetime!(2000-01-01 0:00 UTC);
    let events = calendar.events(&clock, from, datetime!(2060-01-01 0:00 UTC), 1);
    Ok(events.first().ok_or("no event")?.start_text())
}

#[test]
fn names_of_zones() -> TestResult {
    for (name, expected) in [
        ("Europe/Berlin", "2027-07-01T07:00:00+00:00"),
        ("\"Europe/Berlin\"", "2027-07-01T07:00:00+00:00"),
        ("Europe/Kiev", "2027-07-01T06:00:00+00:00"),
        ("W. Europe Standard Time", "2027-07-01T07:00:00+00:00"),
        ("Turkey Standard Time", "2027-07-01T06:00:00+00:00"),
        // Names that Windows has only had since 2026.
        ("Alberta Standard Time", "2027-07-01T15:00:00+00:00"),
        ("Central Asia Standard Time", "2027-07-01T03:00:00+00:00"),
        (
            "/example.org/a/b/America/Argentina/Ushuaia",
            "2027-07-01T12:00:00+00:00",
        ),
        (
            "/example.org/20260101_1/America/New_York",
            "2027-07-01T13:00:00+00:00",
        ),
        ("UTC", "2027-07-01T09:00:00+00:00"),
    ] {
        assert_eq!(start("", name, "20270701T090000")?, expected, "{name}");
    }
    assert_eq!(
        start("", "Europe/Berlin", "20270701T090000Z")?,
        "2027-07-01T09:00:00+00:00",
        "it says itself that it is that of Greenwich"
    );
    Ok(())
}

/// A length in hours is time that passes, and one in days goes by the clock. An
/// end is what the clock shows.
#[test]
fn how_long_the_night_is_in_which_clocks_are_turned() -> TestResult {
    let start = "DTSTART;TZID=Europe/Berlin:20271030T120000";
    for (end, expected) in [
        ("DURATION:PT24H", "2027-10-31T11:00:00+01:00"),
        ("DURATION:P1D", "2027-10-31T12:00:00+01:00"),
        (
            "DTEND;TZID=Europe/Berlin:20271031T120000",
            "2027-10-31T12:00:00+01:00",
        ),
    ] {
        let calendar = calendar(&format!("BEGIN:VEVENT\n{start}\n{end}\nEND:VEVENT"))?;
        let next = calendar.next(&clock("Europe/Berlin")?, datetime!(2027-01-01 0:00 UTC));
        assert_eq!(next.ok_or("no event")?.end_text(), expected, "{end}");
    }
    Ok(())
}

/// `X-WR-TIMEZONE` is the zone of the times that name none.
#[test]
fn the_zone_of_a_whole_calendar() -> TestResult {
    let events = "BEGIN:VEVENT
        SUMMARY:none
        DTSTART:20270105T090000
        DURATION:PT1H
        RRULE:FREQ=DAILY;COUNT=5
        EXDATE:20270106T090000
        RDATE:20270120T090000
        UID:1
        END:VEVENT
        BEGIN:VEVENT
        SUMMARY:moved
        RECURRENCE-ID:20270107T090000
        DTSTART:20270107T120000
        DTEND:20270107T130000
        UID:1
        END:VEVENT
        BEGIN:VEVENT
        SUMMARY:its
        DTSTART;TZID=Asia/Tokyo:20270201T090000
        DTEND;TZID=Asia/Tokyo:20270201T100000
        END:VEVENT
        BEGIN:VEVENT
        SUMMARY:greenwich
        DTSTART:20270202T090000Z
        DTEND:20270202T100000Z
        END:VEVENT
        BEGIN:VEVENT
        SUMMARY:day
        DTSTART:20270203
        END:VEVENT";
    let shown = |zones: &str| -> Result<_, Box<dyn std::error::Error>> {
        let calendar = calendar(&format!("{zones}{events}"))?;
        let from = datetime!(2027-01-01 0:00 UTC);
        let found = shown(&calendar, "UTC", from, datetime!(2028-01-01 0:00 UTC))?;
        let starts = found.iter().map(|line| {
            let mut words = line.split(' ');
            let start = words.next().unwrap_or_default().replace(":00:00+00:00", "");
            format!("{start} {}", words.next_back().unwrap_or_default())
        });
        Ok(starts.collect::<Vec<_>>())
    };
    let with = |hour: &str, moved: &str| {
        [
            format!("2027-01-05T{hour} none"),
            format!("2027-01-07T{moved} moved"),
            format!("2027-01-08T{hour} none"),
            format!("2027-01-09T{hour} none"),
            format!("2027-01-20T{hour} none"),
            "2027-02-01T00 its".to_owned(),
            "2027-02-02T09 greenwich".to_owned(),
            "2027-02-03 day".to_owned(),
        ]
    };
    assert_eq!(shown("")?, with("09", "12"));
    assert_eq!(shown("X-WR-TIMEZONE:\n")?, with("09", "12"));
    assert_eq!(shown("X-WR-TIMEZONE:UTC\n")?, with("09", "12"));
    let new_york = with("14", "17");
    assert_eq!(shown("X-WR-TIMEZONE:America/New_York\n")?, new_york);
    let windows = shown("X-WR-TIMEZONE:Eastern Standard Time\n")?;
    assert_eq!(windows, new_york);
    let described = format!("{DESCRIBED}X-WR-TIMEZONE:Our place\n");
    assert_eq!(shown(&described)?, with("08", "11"));
    Ok(())
}

/// When nobody knows it, that is told once, and the times are those of the home.
#[test]
fn a_whole_calendar_in_a_zone_that_nobody_knows() -> TestResult {
    let events = "BEGIN:VEVENT\nDTSTART:20270105T090000\nDTEND:20270105T100000\nEND:VEVENT";
    let calendar = text(&format!("X-WR-TIMEZONE:Mars/Olympus\n{events}"));
    let read = Calendar::read(calendar.as_bytes())?;
    let told: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        told,
        [
            "line 2: nobody knows the time zone `Mars/Olympus`, and its times are taken for those \
             of your home"
        ]
    );
    let next = read
        .calendar
        .next(&clock("Europe/Istanbul")?, datetime!(2027-01-01 0:00 UTC));
    let next = next.ok_or("no event")?;
    assert_eq!(next.start_text(), "2027-01-05T09:00:00+03:00");
    Ok(())
}

/// The zone that is described is Berlin, every six hours through some years,
/// and each quarter of an hour around the nights in which clocks are turned.
#[test]
fn a_zone_that_is_described() -> TestResult {
    let mut times = Vec::new();
    for year in [2001, 2026, 2027, 2058] {
        for month in 1..=12 {
            for day in 1..=28 {
                times.push(format!(
                    "{year}{month:02}{day:02}T{:02}0000",
                    (day * 7) % 24
                ));
            }
        }
    }
    for day in ["20270328", "20271031"] {
        for hour in 0..5 {
            times.extend(["00", "15", "30", "45"].map(|m| format!("{day}T{hour:02}{m}00")));
        }
    }
    let all = |zones: &str, name: &str| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let event = |time: &String| {
            format!("BEGIN:VEVENT\nSUMMARY:{time}\nDTSTART;TZID={name}:{time}\nEND:VEVENT\n")
        };
        let events: String = times.iter().map(event).collect();
        let calendar = calendar(&format!("{zones}{events}"))?;
        let (from, to) = (
            datetime!(2000-01-01 0:00 UTC),
            datetime!(2060-01-01 0:00 UTC),
        );
        let events = calendar.events(&clock("UTC")?, from, to, 10_000);
        let mut events: Vec<String> = events.iter().map(line).collect();
        events.sort();
        Ok(events)
    };
    let (described, named) = (all(DESCRIBED, "Our place")?, all("", "Europe/Berlin")?);
    assert_eq!(described.len(), times.len());
    for (described, named) in described.iter().zip(&named) {
        assert_eq!(described, named);
    }
    Ok(())
}

#[test]
fn other_descriptions() -> TestResult {
    // One offset for ever, and a turn on some days that are listed.
    let zone = "BEGIN:VTIMEZONE
        TZID:Island
        BEGIN:STANDARD
        DTSTART:20200101T000000
        TZOFFSETFROM:+0000
        TZOFFSETTO:-0330
        END:STANDARD
        BEGIN:DAYLIGHT
        DTSTART:20270601T000000
        RDATE:20270601T000000,20290601T000000
        TZOFFSETFROM:-0330
        TZOFFSETTO:-023015
        END:DAYLIGHT
        END:VTIMEZONE\n";
    let at = |time| start(zone, "Island", time);
    assert_eq!(at("20190101T120000")?, "2019-01-01T12:00:00+00:00");
    assert_eq!(at("20270501T120000")?, "2027-05-01T15:30:00+00:00");
    assert_eq!(at("20270701T120000")?, "2027-07-01T14:30:15+00:00");
    // The clocks are turned for the last time at the very end of a rule, which
    // is given in Greenwich.
    let last = DESCRIBED.replace("BYMONTH=3", "BYMONTH=3;UNTIL=20260329T010000Z");
    let last = |time| start(&last, "Our place", time);
    assert_eq!(last("20260701T090000")?, "2026-07-01T07:00:00+00:00");
    assert_eq!(last("20270701T090000")?, "2027-07-01T08:00:00+00:00");
    // A name that the world knows counts before its description, and the
    // description can stand behind the event.
    let wrong = DESCRIBED.replace("Our place", "Asia/Tokyo");
    assert_eq!(
        start(&wrong, "Asia/Tokyo", "20270701T090000")?,
        "2027-07-01T00:00:00+00:00"
    );
    let event = "BEGIN:VEVENT\nDTSTART;TZID=Our place:20270701T090000\nEND:VEVENT\n";
    let calendar = calendar(&format!("{event}{DESCRIBED}"))?;
    let next = calendar.next(&clock("UTC")?, datetime!(2027-01-01 0:00 UTC));
    let next = next.map(|event| event.start_text());
    assert_eq!(next.as_deref(), Some("2027-07-01T07:00:00+00:00"));
    Ok(())
}

/// The name of a zone is a text, in which a comma has a mark in front of it.
/// Between the quotes of a parameter it has none.
#[test]
fn a_name_with_a_comma() -> TestResult {
    let zone = DESCRIBED.replace("Our place", "(UTC+01:00) Amsterdam\\, Berlin");
    assert_eq!(
        start(
            &zone,
            "\"(UTC+01:00) Amsterdam, Berlin\"",
            "20270701T090000"
        )?,
        "2027-07-01T07:00:00+00:00"
    );
    // Some programs write it there all the same.
    assert_eq!(
        start(
            &zone,
            "\"(UTC+01:00) Amsterdam\\, Berlin\"",
            "20270701T090000"
        )?,
        "2027-07-01T07:00:00+00:00"
    );
    Ok(())
}

/// A description that makes no sense is told, and its times are those of the
/// home.
#[test]
fn a_description_that_makes_no_sense() -> TestResult {
    let text = format!(
        "BEGIN:VCALENDAR\n{}BEGIN:VEVENT\nDTSTART;TZID=Our place:20270701T090000\nEND:VEVENT\n\
         END:VCALENDAR\n",
        DESCRIBED.replace("TZOFFSETFROM:+0200", "TZOFFSETFROM:late")
    );
    let read = Calendar::read(text.replace("    ", "").as_bytes())?;
    let problems: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        problems,
        [
            "line 7: `late` is no day and no time, and is left out",
            "line 18: nobody knows the time zone `Our place`, and its times are taken for those of \
             your home"
        ]
    );
    Ok(())
}

/// An event is at the same time by the clock in summer and in winter. One at a
/// time that the clocks leave out is later by as much, and one that they show
/// twice is the first of the two.
#[test]
fn the_nights_in_which_clocks_are_turned() -> TestResult {
    let nightly = |home: &str, start: &str, from, to| {
        let calendar = calendar(&format!(
            "BEGIN:VEVENT\nSUMMARY:.\n{start}\nDURATION:PT30M\nRRULE:FREQ=DAILY\nEND:VEVENT"
        ))?;
        shown(&calendar, home, from, to)
    };
    let spring = (
        datetime!(2027-03-27 0:00 UTC),
        datetime!(2027-03-29 12:00 UTC),
    );
    let autumn = (
        datetime!(2027-10-30 0:00 UTC),
        datetime!(2027-11-01 12:00 UTC),
    );
    let berlin = "DTSTART;TZID=Europe/Berlin:20270101T023000";
    assert_eq!(
        nightly("Europe/Berlin", berlin, spring.0, spring.1)?,
        [
            "2027-03-27T02:30:00+01:00 2027-03-27T03:00:00+01:00 .",
            "2027-03-28T03:30:00+02:00 2027-03-28T04:00:00+02:00 .",
            "2027-03-29T02:30:00+02:00 2027-03-29T03:00:00+02:00 ."
        ]
    );
    let expected = [
        "2027-10-30T02:30:00+02:00 2027-10-30T03:00:00+02:00 .",
        "2027-10-31T02:30:00+02:00 2027-10-31T02:00:00+01:00 .",
        "2027-11-01T02:30:00+01:00 2027-11-01T03:00:00+01:00 .",
    ];
    assert_eq!(
        nightly("Europe/Berlin", berlin, autumn.0, autumn.1)?,
        expected
    );
    // The same without a zone: it is that of the home.
    let own = "DTSTART:20270101T023000";
    assert_eq!(
        nightly("Europe/Berlin", own, spring.0, spring.1)?[1],
        "2027-03-28T03:30:00+02:00 2027-03-28T04:00:00+02:00 ."
    );
    // On the same days, long after the clocks were turned.
    let morning = "DTSTART:20270101T100000";
    let mornings = |(from, to)| nightly("Europe/Berlin", morning, from, to);
    assert_eq!(
        [&mornings(spring)?[1], &mornings(autumn)?[1]],
        [
            "2027-03-28T10:00:00+02:00 2027-03-28T10:30:00+02:00 .",
            "2027-10-31T10:00:00+01:00 2027-10-31T10:30:00+01:00 ."
        ]
    );
    // At a quarter past two for the second time, it has begun at half past two
    // for the first time.
    let long = calendar(&format!(
        "BEGIN:VEVENT\nSUMMARY:.\n{berlin}\nDURATION:PT2H\nRRULE:FREQ=DAILY\nEND:VEVENT"
    ))?;
    let (from, to) = (
        datetime!(2027-10-31 1:00 UTC),
        datetime!(2027-10-31 1:15 UTC),
    );
    assert_eq!(
        shown(&long, "Europe/Berlin", from, to)?,
        ["2027-10-31T02:30:00+02:00 2027-10-31T03:30:00+01:00 ."]
    );
    assert_eq!(nightly("Europe/Berlin", own, autumn.0, autumn.1)?, expected);
    // A day begins at midnight there, whatever happens in its night.
    let day = "DTSTART:20270101";
    let days = nightly("Europe/Berlin", day, spring.0, spring.1)?;
    assert_eq!(
        days.first().map(String::as_str),
        Some("2027-03-27 2027-03-28 .")
    );
    Ok(())
}

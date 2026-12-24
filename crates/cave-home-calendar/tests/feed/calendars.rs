// SPDX-License-Identifier: Apache-2.0
//! Whole calendars, against the package that Home Assistant reads them with.

use crate::support::{TestResult, clock};
use cave_home_calendar::feed::Calendar;
use time::macros::format_description;
use time::{Duration, OffsetDateTime, PrimitiveDateTime};

/// What the clock of `zone` shows, as a moment. Never one that it shows twice.
fn moment(text: &str, zone: &str) -> Result<OffsetDateTime, Box<dyn std::error::Error>> {
    let form = format_description!("[year][month][day]T[hour][minute][second]");
    let wall = PrimitiveDateTime::parse(text, &form)?;
    let clock = clock(zone)?;
    let as_utc = wall.assume_utc();
    let offsets = [Duration::DAY, -Duration::DAY].map(|far| clock.show(as_utc + far).offset());
    let moments = offsets.map(|offset| wall.assume_offset(offset));
    let is_it = |moment: &&OffsetDateTime| clock.show(**moment).time() == wall.time();
    Ok(*moments.iter().find(is_it).unwrap_or(&moments[1]))
}

/// 200 calendars that a row of random numbers has made. `CAVE_HOME_CALENDARS`
/// names a longer file of `tests/tools/calendars.py`.
#[test]
fn hundreds_of_calendars() -> TestResult {
    let text = match std::env::var_os("CAVE_HOME_CALENDARS") {
        Some(path) => std::fs::read_to_string(path)?,
        None => include_str!("calendars.txt").to_owned(),
    };
    compare(&text)
}

/// 200 more, with the rules and forms that the package reads since 14.0.
#[test]
fn hundreds_of_newer_calendars() -> TestResult {
    compare(include_str!("newer.txt"))
}

fn compare(text: &str) -> TestResult {
    let mut wrong = Vec::new();
    let mut count = 0;
    for one in text.trim_end().split("\n\n") {
        let (calendar, asked) = one.split_once("\nEND:VCALENDAR\n").ok_or("no end")?;
        let calendar = format!("{calendar}\nEND:VCALENDAR\n");
        let mut expected: Vec<&str> = asked.lines().collect();
        let mut asked = expected.remove(0).split(' ');
        let mut word = || asked.next().ok_or("too short");
        let (zone, from, to) = (word()?, word()?, word()?);
        let read = Calendar::read(calendar.as_bytes())?;
        assert!(read.problems.is_empty(), "{:?}\n{one}", read.problems);
        let (from, to) = (moment(from, zone)?, moment(to, zone)?);
        let events = read.calendar.events(&clock(zone)?, from, to, 1000);
        let found = events.iter().map(|event| {
            let id = event.recurrence_id().unwrap_or("None");
            let (start, end) = (event.start_text(), event.end_text());
            format!("{start} {end} {id} {}", event.summary())
        });
        let mut found: Vec<String> = found.collect();
        // Two that are at the same time can be in either order.
        found.sort();
        expected.sort_unstable();
        count += 1;
        if found != expected {
            wrong.push(format!("{one}\n--- found\n{}\n", found.join("\n")));
        }
    }
    assert!(count >= 200, "{count}");
    let first: Vec<String> = wrong.iter().take(4).cloned().collect();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        first.join("\n")
    );
    Ok(())
}

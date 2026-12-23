// SPDX-License-Identifier: Apache-2.0
//! What the tests share.

use cave_home_automation::clock::Clock;
use cave_home_calendar::feed::{Calendar, Event};
use time::OffsetDateTime;

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

pub fn clock(zone: &str) -> Result<Clock, Box<dyn std::error::Error>> {
    Ok(Clock::system().in_zone(zone)?)
}

/// The calendar with `lines` in it, of which nothing is wrong.
pub fn calendar(lines: &str) -> Result<Calendar, Box<dyn std::error::Error>> {
    let read = Calendar::read(text(lines).as_bytes())?;
    if read.problems.is_empty() {
        Ok(read.calendar)
    } else {
        Err(format!("{:?}", read.problems).into())
    }
}

/// The text of that calendar. The lines begin in its second one.
pub fn text(lines: &str) -> String {
    let lines = lines.trim().lines().map(str::trim_start);
    let lines: Vec<&str> = lines.collect();
    format!(
        "BEGIN:VCALENDAR\r\n{}\r\nEND:VCALENDAR\r\n",
        lines.join("\r\n")
    )
}

/// The events between the two, each as `start end summary`.
pub fn shown(
    calendar: &Calendar,
    zone: &str,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let events = calendar.events(&clock(zone)?, from, to, 1000);
    Ok(events.iter().map(line).collect())
}

pub fn line(event: &Event) -> String {
    format!(
        "{} {} {}",
        event.start_text(),
        event.end_text(),
        event.summary()
    )
}

// SPDX-License-Identifier: Apache-2.0
//! The service `calendar.create_event`, for a calendar that the home keeps itself.
//!
//! An event goes into the file as one more block of lines, and everything that is
//! there stays as it is. So it does not matter which program has made the file.
//!
//! # Upstream: `homeassistant/components/calendar/services.py`
//!   (`CREATE_EVENT_SCHEMA`, `_validate_timespan`) and
//!   `homeassistant/components/local_calendar/calendar.py` (`async_create_event`)

use super::calendars::PLATFORM;
use super::service::{Moment, moment, unsuitable};
use crate::feed::{Calendar, LONGEST_TEXT, home_second, home_wall};
use cave_home_hub::service::{EntityService, Field, Fields, Whom};
use cave_home_hub::{Clock, ControlError};
use jiff::civil::{Date, DateTime};
use jiff::{Span, ToSpan as _};
use uuid::Uuid;

/// `CalendarEntityFeature.CREATE_EVENT`.
pub const CREATE_EVENT: u32 = 1;

/// A calendar without an event.
const EMPTY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//cave-home//calendar//EN\r\n\
                     END:VCALENDAR\r\n";

/// The most days that an event can be away.
const FARTHEST: i64 = 36_500;

/// The longest line, in bytes, without its end (RFC 5545, section 3.1).
const LINE: usize = 75;

/// An event that somebody wants to have in the calendar.
#[derive(Debug, Clone)]
pub struct New {
    summary: String,
    description: String,
    location: String,
    when: When,
}

#[derive(Debug, Clone, Copy)]
enum When {
    /// From the one day until the other, which does not count.
    Days(Date, Date),
    /// One day, so many days from now.
    In(i64),
    Times(Moment, Moment),
}

pub fn create_event() -> EntityService<New> {
    let whom = Whom::Platform {
        platform: PLATFORM,
        domain: PLATFORM,
    };
    EntityService::new(PLATFORM, "create_event", whom, read)
        .takes(&[
            "summary",
            "description",
            "location",
            "start_date_time",
            "end_date_time",
            "start_date",
            "end_date",
            "in",
        ])
        .needs(&[CREATE_EVENT])
}

fn read(fields: Fields<'_>) -> Result<New, String> {
    let summary = text(fields.need("summary")?)?;
    let other = |name| fields.get(name).map(text).transpose();
    let (description, location) = (other("description")?, other("location")?);
    let start = fields.one_of(&["start_date_time", "start_date", "in"])?;
    let start = start.ok_or("needs a `start_date_time`, a `start_date` or an `in`")?;
    let end = |name| {
        let end = fields.get(name);
        end.ok_or_else(|| format!("needs an `{name}` as well"))
    };
    let when = match start.name() {
        "in" => When::In(days(start)?),
        "start_date" => When::Days(day(start)?, day(end("end_date")?)?),
        _ => When::Times(moment(start)?, moment(end("end_date_time")?)?),
    };
    match when {
        When::Times(Moment::Wall(start), Moment::Wall(end)) => in_order(&start, &end)?,
        When::Times(Moment::Second(start), Moment::Second(end)) => in_order(&start, &end)?,
        When::Times(..) => {
            return Err("says how far it is from Greenwich at one end only".to_owned());
        }
        When::Days(start, end) => in_order(&start, &end)?,
        When::In(_) => {}
    }
    Ok(New {
        summary,
        description: description.unwrap_or_default(),
        location: location.unwrap_or_default(),
        when,
    })
}

fn in_order<T: Ord>(start: &T, end: &T) -> Result<(), String> {
    if start < end {
        Ok(())
    } else {
        Err("cannot be done — the event has to end after it begins".to_owned())
    }
}

fn text(field: Field<'_>) -> Result<String, String> {
    let text = field.text()?;
    if text.len() > LONGEST_TEXT {
        return Err(field.takes("a shorter text"));
    }
    Ok(text)
}

/// `2027-01-05`.
fn day(field: Field<'_>) -> Result<Date, String> {
    let text = field.value().as_str().unwrap_or_default().trim();
    let day = Some(text).filter(|text| text.len() == 10);
    let day = day.and_then(|text| text.parse().ok());
    day.ok_or_else(|| field.takes("a day like `2027-01-05`"))
}

/// `{ days: 2 }` or `{ weeks: 1 }`.
fn days(field: Field<'_>) -> Result<i64, String> {
    let takes = || field.takes("`days` or `weeks`, and a whole number,");
    let within = field.value().as_object().ok_or_else(takes)?;
    let mut within = within.iter();
    let (Some((name, count)), None) = (within.next(), within.next()) else {
        return Err(takes());
    };
    let count = match count {
        serde_json::Value::String(text) => text.trim().parse().ok(),
        count => count.as_i64(),
    };
    let days = match name.as_str() {
        "days" => count,
        "weeks" => count.and_then(|weeks: i64| weeks.checked_mul(7)),
        _ => None,
    };
    let days = days.filter(|days| (0..=FARTHEST).contains(days));
    days.ok_or_else(takes)
}

impl New {
    /// The text of a calendar with this event in it, which was `before`.
    ///
    /// # Errors
    /// Nobody can read what was there, or the calendar would be too long.
    pub fn put_into(
        &self,
        before: Option<Vec<u8>>,
        clock: &Clock,
    ) -> Result<(Vec<u8>, Calendar), ControlError> {
        let mut text = before.unwrap_or_else(|| EMPTY.as_bytes().to_vec());
        let place = Calendar::read(&text).ok().and_then(|_| end_of(&text));
        // It may have a year of a family in it.
        let place = place.ok_or_else(|| {
            unsuitable(
                "the file of this calendar cannot be read, so nothing was added to it — the log \
                 of your home says what is wrong",
            )
        })?;
        let event = self.lines(names_a_zone(&text), clock)?;
        // The line in front of it may have no end.
        text.splice(place..place, event.into_bytes());
        let read = Calendar::read(&text).map_err(|problem| unsuitable(&problem.to_string()))?;
        Ok((text, read.calendar))
    }

    /// The event as lines. Its times are those of the clock on the wall, as Home
    /// Assistant writes them, but in a calendar that has a zone of its own and in the
    /// hour that the clocks show twice.
    fn lines(&self, has_zone: bool, clock: &Clock) -> Result<String, ControlError> {
        let far = |_| unsuitable("nobody has a calendar for that time");
        let (start, end) = match self.when {
            When::Days(start, end) => (whole(start), whole(end)),
            When::In(days) => {
                let (today, one) = (home_wall(clock, clock.now()).date(), 1.day());
                let day = today.checked_add(Span::new().days(days)).map_err(far)?;
                (whole(day), whole(day.checked_add(one).map_err(far)?))
            }
            When::Times(start, end)
                if has_zone || is_unclear(start, clock)? || is_unclear(end, clock)? =>
            {
                let second = |moment: Moment| {
                    let moment = moment.at(clock)?.unix_timestamp();
                    let moment = jiff::Timestamp::from_second(moment).map_err(far)?;
                    let moment = jiff::tz::Offset::UTC.to_datetime(moment);
                    Ok::<_, ControlError>(format!(":{}Z", wall(moment)))
                };
                (second(start)?, second(end)?)
            }
            When::Times(start, end) => {
                let time = |moment: Moment| {
                    Ok::<_, ControlError>(match moment {
                        Moment::Wall(time) => time,
                        Moment::Second(_) => home_wall(clock, moment.at(clock)?),
                    })
                };
                (
                    format!(":{}", wall(time(start)?)),
                    format!(":{}", wall(time(end)?)),
                )
            }
        };
        let now = jiff::Timestamp::from_second(clock.now().unix_timestamp()).map_err(far)?;
        let now = wall(jiff::tz::Offset::UTC.to_datetime(now));
        let mut lines = vec![
            "BEGIN:VEVENT".to_owned(),
            format!("DTSTAMP:{now}Z"),
            format!("UID:{}", Uuid::new_v4()),
            format!("DTSTART{start}"),
            format!("DTEND{end}"),
            format!("SUMMARY:{}", escaped(&self.summary)),
        ];
        for (name, text) in [
            ("DESCRIPTION", &self.description),
            ("LOCATION", &self.location),
        ] {
            if !text.is_empty() {
                lines.push(format!("{name}:{}", escaped(text)));
            }
        }
        lines.push(format!("CREATED:{now}Z"));
        lines.push("END:VEVENT".to_owned());
        Ok(lines.iter().map(|line| folded(line)).collect())
    }
}

/// Whether the clock on the wall shows `moment` twice, and the other one is meant
/// when only its time is written down.
fn is_unclear(moment: Moment, clock: &Clock) -> Result<bool, ControlError> {
    let Moment::Second(second) = moment else {
        return Ok(false);
    };
    let wall = home_wall(clock, moment.at(clock)?);
    Ok(home_second(clock, wall) != second)
}

fn whole(day: Date) -> String {
    format!(";VALUE=DATE:{}", day.strftime("%Y%m%d"))
}

fn wall(time: DateTime) -> String {
    time.strftime("%Y%m%dT%H%M%S").to_string()
}

/// `text` as it stands in a calendar (RFC 5545, section 3.3.11). It cannot begin
/// another line.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.replace("\r\n", "\n").chars() {
        match letter {
            '\n' | '\r' => escaped.push_str("\\n"),
            '\\' | ';' | ',' => escaped.extend(['\\', letter]),
            '\t' => escaped.push('\t'),
            _ if letter.is_control() => {}
            _ => escaped.push(letter),
        }
    }
    escaped
}

/// `line` with its end, broken where it is too long, and never within a letter.
fn folded(line: &str) -> String {
    let mut folded = String::with_capacity(line.len() + 8);
    let mut length = 0;
    for letter in line.chars() {
        if length + letter.len_utf8() > LINE {
            folded.push_str("\r\n ");
            length = 1;
        }
        folded.push(letter);
        length += letter.len_utf8();
    }
    folded + "\r\n"
}

/// The lines of `text`, each with the place at which it begins.
fn lines(text: &[u8]) -> impl DoubleEndedIterator<Item = (usize, &[u8])> {
    let mut place = 0;
    let lines: Vec<_> = text
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| {
            let begins = place;
            place += line.len();
            (begins, line)
        })
        .collect();
    lines.into_iter()
}

/// Where the last line of the calendar begins.
fn end_of(text: &[u8]) -> Option<usize> {
    let is_end = |(_, line): &(usize, &[u8])| {
        line.trim_ascii().eq_ignore_ascii_case(b"END:VCALENDAR")
            && !line.starts_with(b" ")
            && !line.starts_with(b"\t")
    };
    lines(text).rev().find(is_end).map(|(place, _)| place)
}

/// Whether the times without a zone are not those of the home.
fn names_a_zone(text: &[u8]) -> bool {
    let name = b"X-WR-TIMEZONE";
    lines(text).any(|(_, line)| {
        line.get(..name.len())
            .is_some_and(|begins| begins.eq_ignore_ascii_case(name))
    })
}

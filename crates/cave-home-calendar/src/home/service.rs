// SPDX-License-Identifier: Apache-2.0
//! The service `calendar.get_events`.
//!
//! # Upstream: `homeassistant/components/calendar/services.py`
//!   (`SERVICE_GET_EVENTS_SCHEMA`, `async_get_events_service`)

use super::calendars::PLATFORM;
use super::group::Read;
use crate::feed::{Event, home_second};
use cave_home_hub::service::{EntityService, Field, Fields, Whom};
use cave_home_hub::{Clock, ControlError, Said, SupportsResponse};
use jiff::Timestamp;
use jiff::civil::DateTime;
use serde_json::{Map, Value, json};
use std::time::Duration;
use time::OffsetDateTime;

/// The most events in one answer, and the most bytes of their texts.
const MOST: usize = 5000;
const MOST_TEXT: usize = 4 * 1024 * 1024;

/// The time somebody asks for.
#[derive(Debug, Clone, Copy)]
pub struct Asked {
    start: Option<Moment>,
    end: End,
}

/// As it is written: by the clock of the home, or by that of Greenwich.
#[derive(Debug, Clone, Copy)]
pub enum Moment {
    Wall(DateTime),
    Second(i64),
}

#[derive(Debug, Clone, Copy)]
enum End {
    At(Moment),
    After(Duration),
}

pub fn get_events() -> EntityService<Asked> {
    let whom = Whom::Platform {
        platform: PLATFORM,
        domain: PLATFORM,
    };
    EntityService::new(PLATFORM, "get_events", whom, read)
        .takes(&["start_date_time", "end_date_time", "duration"])
        .answers(SupportsResponse::Only)
}

fn read(fields: Fields<'_>) -> Result<Asked, String> {
    let start = fields.get("start_date_time").map(moment).transpose()?;
    let end = fields.one_of(&["end_date_time", "duration"])?;
    let end = end.ok_or("needs an `end_date_time` or a `duration`")?;
    let end = if end.name() == "duration" {
        let length = end.duration()?;
        if length.is_zero() {
            return Err(end.takes("more than no time"));
        }
        End::After(length)
    } else {
        End::At(moment(end)?)
    };
    Ok(Asked { start, end })
}

/// `2027-01-05 09:00:00`, perhaps with how far it is from Greenwich behind it.
pub fn moment(field: Field<'_>) -> Result<Moment, String> {
    let text = field.value().as_str().unwrap_or_default().trim();
    let second = text.parse::<Timestamp>().ok();
    let second = second.map(|moment| Moment::Second(moment.as_second()));
    let wall = || text.parse::<DateTime>().ok().map(Moment::Wall);
    second
        .or_else(wall)
        .ok_or_else(|| field.takes("a day and a time like `2027-01-05 09:00:00`"))
}

impl Moment {
    pub fn at(self, clock: &Clock) -> Result<OffsetDateTime, ControlError> {
        let second = match self {
            Self::Wall(wall) => home_second(clock, wall),
            Self::Second(second) => second,
        };
        OffsetDateTime::from_unix_timestamp(second)
            .map_err(|_| unsuitable("nobody has a calendar for that time"))
    }
}

pub fn unsuitable(why: &str) -> ControlError {
    ControlError::Unsuitable(why.to_owned())
}

/// The events of `calendar` that somebody has asked for.
pub fn answer(calendar: &Read, clock: &Clock, asked: Asked) -> Result<Value, ControlError> {
    let start = asked.start.map(|start| start.at(clock)).transpose()?;
    let start = start.unwrap_or_else(|| clock.now());
    let end = match asked.end {
        End::At(end) => end.at(clock)?,
        End::After(length) => start
            .checked_add(time::Duration::try_from(length).unwrap_or(time::Duration::MAX))
            .ok_or_else(|| unsuitable("nobody has a calendar for that time"))?,
    };
    if end <= start {
        return Err(unsuitable("the `end_date_time` has to be behind the start"));
    }
    let events = calendar.events(clock, start, end, MOST + 1);
    if events.len() > MOST {
        let why = format!("there are more than {MOST} events — ask for a shorter time");
        return Err(ControlError::Unsuitable(why));
    }
    let length = |event: &Event| {
        let texts = [
            event.description(),
            event.location(),
            event.uid(),
            event.rrule(),
        ];
        let texts = texts.into_iter().flatten().map(str::len);
        event.summary().len() + texts.sum::<usize>()
    };
    if events.iter().map(length).sum::<usize>() > MOST_TEXT {
        let why = "the events say too much for one answer — ask for a shorter time";
        return Err(unsuitable(why));
    }
    let events: Vec<Value> = events
        .iter()
        .map(|event| Value::Object(said(event)))
        .collect();
    Ok(json!({ "events": events }))
}

/// What everybody is told about `event`.
fn said(event: &Event) -> Map<String, Value> {
    let mut said = Map::from_iter([
        ("start".to_owned(), json!(event.start_text())),
        ("end".to_owned(), json!(event.end_text())),
        ("summary".to_owned(), json!(event.summary())),
    ]);
    let mut say = |name: &str, text: Option<&str>| {
        said.extend(text.map(|text| (name.to_owned(), json!(text))));
    };
    say("description", event.description());
    say("location", event.location());
    say("status", event.status());
    said
}

/// The same with what a rule knows besides, once it asks (`CalendarEvent.as_dict`).
pub fn said_later(event: &Event) -> Said {
    let event = event.clone();
    Said::new(move || said_to_rules(&event))
}

fn said_to_rules(event: &Event) -> Map<String, Value> {
    let mut said = said(event);
    for (name, text) in [
        ("uid", event.uid()),
        ("recurrence_id", event.recurrence_id()),
        ("rrule", event.rrule()),
    ] {
        said.extend(text.map(|text| (name.to_owned(), json!(text))));
    }
    said.insert("all_day".to_owned(), json!(event.all_day));
    said
}

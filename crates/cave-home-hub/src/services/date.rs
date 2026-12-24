// SPDX-License-Identifier: Apache-2.0
//! `date.set_value` with a `date` like `2026-12-24`, `time.set_value` with a
//! `time` like `07:30` or `07:30:15`, and `datetime.set_value` with both as one
//! `datetime` (`components/{date,time,datetime}/services.py`).

use super::{Kind, Service, always};
use crate::command::{Date, OffsetDateTime};
use crate::{Clock, Command};
use cave_home_automation::clock::time_of_day;
use time::{Duration, Month, PrimitiveDateTime, UtcOffset};

pub const DATE: Kind = Kind {
    domain: "date",
    features: |_| 0,
    services: &[Service {
        name: "set_value",
        takes: &[&["date"]],
        needs: &[],
        read: |fields| {
            let field = fields.need("date")?;
            let date = field.value().as_str().and_then(date);
            let date = date.ok_or_else(|| field.takes("a date like `2026-12-24`"))?;
            Ok(always(Command::Date(date)))
        },
    }],
};

pub const TIME: Kind = Kind {
    domain: "time",
    features: |_| 0,
    services: &[Service {
        name: "set_value",
        takes: &[&["time"]],
        needs: &[],
        read: |fields| {
            let field = fields.need("time")?;
            let time = field.value().as_str().and_then(time_of_day);
            let time = time.ok_or_else(|| field.takes("a time like `07:30`"))?;
            Ok(always(Command::Time(time)))
        },
    }],
};

pub const DATETIME: Kind = Kind {
    domain: "datetime",
    features: |_| 0,
    services: &[Service {
        name: "set_value",
        takes: &[&["datetime"]],
        needs: &[],
        read: |fields| {
            let field = fields.need("datetime")?;
            let given = field.value().as_str();
            let moment = given.and_then(|text| moment(text, fields.clock()));
            let moment =
                moment.ok_or_else(|| field.takes("a date and a time like `2026-12-24 07:30`"))?;
            Ok(always(Command::DateTime(moment)))
        },
    }],
};

/// A year of four digits, a month and a day (`parse_date`, `util/dt.py`).
fn date(text: &str) -> Option<Date> {
    let (year, rest) = text.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    let is_number = |(text, digits): (&str, usize)| {
        text.len() <= digits && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    let parts = [(year, 4), (month, 2), (day, 2)];
    if year.len() < 4 || !parts.into_iter().all(is_number) {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

/// A date and a time, or the beginning of the day (`parse_datetime`,
/// `util/dt.py`). Without an offset from UTC they are what `clock` shows then.
/// What is less than a second is left out.
fn moment(text: &str, clock: &Clock) -> Option<OffsetDateTime> {
    let (day, rest) = text.split_once(['T', ' ']).unwrap_or((text, "00:00"));
    let (time, offset) = rest.split_at(rest.find(['Z', '+', '-']).unwrap_or(rest.len()));
    let is_with_seconds = time.split(':').count() == 3;
    let time = match time.split_once('.') {
        None => time,
        Some((time, less)) if is_with_seconds && less.parse::<u64>().is_ok() => time,
        Some(_) => return None,
    };
    let shown = PrimitiveDateTime::new(date(day)?, time_of_day(time)?);
    let moment = match offset {
        "" => when_it_shows(clock, shown)?,
        "Z" => shown.assume_utc(),
        offset => shown.assume_offset(ahead(offset)?),
    };
    Some(clock.show(moment))
}

/// `+03:00`, `-0330` or `+03`.
fn ahead(offset: &str) -> Option<UtcOffset> {
    let (sign, by) = match offset.split_at_checked(1)? {
        ("+", by) => (1, by),
        ("-", by) => (-1, by),
        _ => return None,
    };
    let by = match by.replace(':', "").split_at_checked(2)? {
        (hours, "") => format!("{hours}:00"),
        (hours, minutes) if minutes.len() == 2 => format!("{hours}:{minutes}"),
        _ => return None,
    };
    let by = time_of_day(&by)?;
    let seconds = i32::from(by.hour()) * 3600 + i32::from(by.minute()) * 60;
    UtcOffset::from_whole_seconds(sign * seconds).ok()
}

/// When `clock` shows `time`. A time that it shows twice, because somebody turns
/// it back, is the first of them. One that it does not show, because somebody
/// turns it forward, is when it would have (`fold=0` in Python).
fn when_it_shows(clock: &Clock, time: PrimitiveDateTime) -> Option<OffsetDateTime> {
    let about = time.assume_utc();
    let offset_at = |moment| clock.show(moment).offset();
    // No place is a whole day away from UTC, and nobody turns a clock twice in
    // two days.
    let before = offset_at(about.checked_sub(Duration::DAY)?);
    let after = offset_at(about.checked_add(Duration::DAY)?);
    let moments = [before, after].map(|offset| time.assume_offset(offset));
    let shown = moments
        .iter()
        .find(|moment| offset_at(**moment) == moment.offset());
    Some(*shown.unwrap_or(&moments[0]))
}

// SPDX-License-Identifier: Apache-2.0
//! Days and times as devices write them and as the home shows them.

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// A day with a time, and the offset from UTC if it says one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub at: PrimitiveDateTime,
    pub offset: Option<UtcOffset>,
}

/// Read `text` as `parse_datetime` of Home Assistant does (`util/dt.py`): a
/// day, with or without a time, with or without an offset.
pub fn read(text: &str) -> Option<Moment> {
    let (day, rest) = text.split_at_checked(text.find(['T', 't', ' ']).unwrap_or(text.len()))?;
    let mut parts = day.splitn(3, '-');
    let mut next = |least: usize, most: usize| {
        let part = parts.next()?;
        let is_number = part.bytes().all(|byte| byte.is_ascii_digit());
        (is_number && (least..=most).contains(&part.len())).then(|| part.parse::<u16>().ok())?
    };
    let (year, month, day) = (next(4, 4)?, next(1, 2)?, next(1, 2)?);
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    let date = Date::from_calendar_date(year.into(), month, u8::try_from(day).ok()?).ok()?;
    let Some(rest) = rest.get(1..) else {
        return Some(Moment {
            at: date.midnight(),
            offset: None,
        });
    };
    let (clock, offset) = offset(rest)?;
    Some(Moment {
        at: PrimitiveDateTime::new(date, time_of_day(clock.trim_end())?),
        offset,
    })
}

/// The time in `text`, which can have an offset from UTC behind it.
pub fn read_time(text: &str) -> Option<Time> {
    time_of_day(offset(text)?.0.trim_end())
}

/// `12:30`, `12:30:15` or `12:30:15.25`.
fn time_of_day(text: &str) -> Option<Time> {
    let (clock, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let mut parts = clock.split(':').map(two_digits);
    let (hour, minute) = (parts.next()??, parts.next()??);
    let second = parts.next().unwrap_or(Some(0))?;
    let is_number = !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit());
    if parts.next().is_some() || !is_number {
        return None;
    }
    // Six digits are all Python has.
    let micros: String = fraction.chars().chain("000000".chars()).take(6).collect();
    Time::from_hms_micro(hour, minute, second, micros.parse().ok()?).ok()
}

fn two_digits(text: &str) -> Option<u8> {
    let is_number = matches!(text.len(), 1 | 2) && text.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| text.parse().ok())?
}

/// The offset at the end of `text`, and what stands before it.
fn offset(text: &str) -> Option<(&str, Option<UtcOffset>)> {
    if let Some(clock) = text.strip_suffix(['Z', 'z']) {
        return Some((clock, Some(UtcOffset::UTC)));
    }
    let Some(place) = text.rfind(['+', '-']) else {
        return Some((text, None));
    };
    let digits: String = text[place + 1..].chars().filter(|c| *c != ':').collect();
    if !digits.is_ascii() {
        return None;
    }
    let (hours, minutes) = match digits.len() {
        2 => (two_digits(&digits)?, 0),
        4 => (two_digits(&digits[..2])?, two_digits(&digits[2..])?),
        _ => return None,
    };
    let sign = if text[place..].starts_with('-') {
        -1
    } else {
        1
    };
    let part = |value: u8| i8::try_from(value).ok().map(|value| sign * value);
    let offset = UtcOffset::from_hms(part(hours)?, part(minutes)?, 0).ok()?;
    Some((&text[..place], Some(offset)))
}

/// How many digits stand behind the seconds.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Digits {
    None,
    Three,
    /// Six, or none for a whole second.
    AsNeeded,
}

/// `at` as Python's `isoformat` writes it.
pub fn write(at: PrimitiveDateTime, offset: Option<UtcOffset>, digits: Digits) -> String {
    let (year, month, day) = (at.year(), u8::from(at.month()), at.day());
    let (hour, minute, second, micro) = at.as_hms_micro();
    let fraction = match digits {
        Digits::Three => format!(".{:03}", micro / 1000),
        Digits::AsNeeded if micro > 0 => format!(".{micro:06}"),
        Digits::AsNeeded | Digits::None => String::new(),
    };
    let offset = offset.map_or_else(String::new, |offset| {
        let (hours, minutes, _) = offset.as_hms();
        let sign = if offset.is_negative() { '-' } else { '+' };
        format!("{sign}{:02}:{:02}", hours.abs(), minutes.abs())
    });
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}{offset}")
}

/// `day` as Python's `isoformat` writes it.
pub fn write_day(day: Date) -> String {
    let (year, month, day) = (day.year(), u8::from(day.month()), day.day());
    format!("{year:04}-{month:02}-{day:02}")
}

/// The same for `time`.
pub fn write_time(time: Time) -> String {
    let (hour, minute, second, micro) = time.as_hms_micro();
    let fraction = if micro > 0 {
        format!(".{micro:06}")
    } else {
        String::new()
    };
    format!("{hour:02}:{minute:02}:{second:02}{fraction}")
}

/// `at` in UTC, `None` if that is in no year with four digits.
pub fn write_utc(at: OffsetDateTime, digits: Digits) -> Option<String> {
    let at = at.checked_to_offset(UtcOffset::UTC)?;
    if at.year() < 1 {
        return None;
    }
    let naive = PrimitiveDateTime::new(at.date(), at.time());
    Some(write(naive, Some(UtcOffset::UTC), digits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_read_and_written_as_in_python() {
        let written =
            |text: &str| read(text).map(|moment| write(moment.at, moment.offset, Digits::AsNeeded));
        let same = [
            "2026-12-23T10:20:30+01:00",
            "2026-12-23T10:20:30.250000-03:30",
            "2026-12-23T10:20:30",
        ];
        for text in same {
            assert_eq!(written(text).as_deref(), Some(text));
        }
        let others = [
            ("2026-12-23", "2026-12-23T00:00:00"),
            ("2026-2-3 4:05", "2026-02-03T04:05:00"),
            ("2026-12-23 10:20:30.5Z", "2026-12-23T10:20:30.500000+00:00"),
            ("2026-12-23T10:20:30+0100", "2026-12-23T10:20:30+01:00"),
            ("2026-12-23T10:20:30 +01", "2026-12-23T10:20:30+01:00"),
            (
                "2026-12-23T10:20:30.123456789",
                "2026-12-23T10:20:30.123456",
            ),
        ];
        for (text, moment) in others {
            assert_eq!(written(text).as_deref(), Some(moment), "{text}");
        }
        let none = [
            "",
            "then",
            "2026",
            "2026-13-01",
            "2026-02-30",
            "26-1-1",
            "2026-12-23T",
            "2026-12-23T10",
            "2026-12-23T25:00",
            "2026-12-23T010:20",
            "2026-12-23T+1:20",
            "2026-12-23T10:20:30+1",
            "2026-12-23T10:20:30.",
            "2026-12-23Tä",
            "2026-12-23T10:20:30+1ä2",
            "2026-12-23T10:20:30+ä1",
        ];
        for text in none {
            assert_eq!(written(text), None, "{text}");
        }
    }

    #[test]
    fn a_moment_is_shown_in_utc() -> Result<(), &'static str> {
        let moment = read("2026-01-01T00:30:15.123456+01:00").ok_or("not read")?;
        let at = moment.at.assume_offset(moment.offset.ok_or("no offset")?);
        assert_eq!(
            write_utc(at, Digits::None).as_deref(),
            Some("2025-12-31T23:30:15+00:00")
        );
        assert_eq!(
            write_utc(at, Digits::Three).as_deref(),
            Some("2025-12-31T23:30:15.123+00:00")
        );
        // At the ends of the calendar.
        for text in ["9999-12-31T23:59:59-01:00", "0001-01-01T00:00:00+01:00"] {
            let moment = read(text).ok_or("not read")?;
            let at = moment.at.assume_offset(moment.offset.ok_or("no offset")?);
            assert_eq!(write_utc(at, Digits::None), None, "{text}");
        }
        Ok(())
    }
}

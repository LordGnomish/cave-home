// SPDX-License-Identifier: Apache-2.0
//! What Home Assistant takes for a yes, a number, a text or a time
//! (`helpers/config_validation.py` and `util/dt.py`): the same for a setting in a
//! file and for what a service is given.

use serde_json::Value;
use time::{Date, Duration, Month, PrimitiveDateTime, Time, UtcOffset};

/// `cv.boolean`
pub fn yes_or_no(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(yes) => Some(*yes),
        Value::String(text) => match text.to_lowercase().trim() {
            "1" | "true" | "yes" | "on" | "enable" => Some(true),
            "0" | "false" | "no" | "off" | "disable" => Some(false),
            _ => None,
        },
        Value::Number(number) => number.as_f64().map(|number| number != 0.0),
        _ => None,
    }
}

/// `vol.Coerce(float)`. What is no number a home can count with, `nan` and
/// `inf`, is none here.
pub fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Bool(yes) => f64::from(u8::from(*yes)),
        Value::String(text) => text.trim().parse().ok()?,
        other => other.as_f64()?,
    };
    number.is_finite().then_some(number)
}

/// `vol.Coerce(int)`: what is behind the point is left out, but a text must
/// not have one.
pub fn whole(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(yes) => Some(i64::from(*yes)),
        Value::String(text) => text.trim().parse().ok(),
        other => other.as_i64().or_else(|| truncated(other.as_f64()?)),
    }
}

/// `real` without what is behind the point, if that fits.
pub fn truncated(real: f64) -> Option<i64> {
    // Without a sign, an exponent or a point it is written out in full.
    format!("{:.0}", real.trunc()).parse().ok()
}

/// `cv.string`: a list, a block and nothing at all are no text.
pub fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(yes) => Some(if *yes { "True" } else { "False" }.to_owned()),
        Value::Number(number) => Some(match (number.as_i64(), number.as_f64()) {
            (None, Some(real)) => python(real),
            _ => number.to_string(),
        }),
        _ => None,
    }
}

/// `number` as Python writes it: always with a point, and with a power of ten
/// if it is very large or very small.
pub fn python(number: f64) -> String {
    let size = number.abs();
    if size != 0.0 && !(1e-4..1e16).contains(&size) {
        let written = format!("{number:e}");
        let (digits, power) = written.split_once('e').unwrap_or((&written, "0"));
        let (sign, power) = power.strip_prefix('-').map_or(('+', power), |p| ('-', p));
        return format!("{digits}e{sign}{power:0>2}");
    }
    let written = number.to_string();
    if written.contains('.') {
        written
    } else {
        written + ".0"
    }
}

/// `cv.icon`: the picture `lamp` of the set `mdi` is `mdi:lamp`.
pub fn icon(value: &Value) -> Option<String> {
    let text = text(value)?;
    let icon = text.trim();
    (icon.contains(':') && !icon.contains(char::is_whitespace)).then(|| icon.to_owned())
}

/// `cv.time_period`: `1:30` is an hour and a half, `1:30:15` has seconds, a
/// number is seconds, and a block names its parts.
pub fn duration(value: &Value) -> Option<Duration> {
    match value {
        Value::Number(_) | Value::Bool(_) => span(number(value)?),
        Value::String(text) => clock_time(text).or_else(|| span(number(value)?)),
        Value::Object(parts) => {
            let mut whole = 0.0;
            if parts.is_empty() {
                return None;
            }
            for (name, part) in parts {
                let length: f64 = match name.as_str() {
                    "days" => 86_400.0,
                    "hours" => 3600.0,
                    "minutes" => 60.0,
                    "seconds" => 1.0,
                    "milliseconds" => 0.001,
                    _ => return None,
                };
                whole = length.mul_add(number(part)?, whole);
            }
            span(whole)
        }
        _ => None,
    }
}

/// Up to 999,999,999 days, the longest Python has.
fn span(seconds: f64) -> Option<Duration> {
    let micros = truncated((seconds * 1e6).round_ties_even())?;
    (seconds.abs() < 86_400.0 * 999_999_999.0).then(|| Duration::microseconds(micros))
}

fn clock_time(text: &str) -> Option<Duration> {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let parts: Vec<&str> = digits.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [hours, minutes] => (hours, minutes, None),
        [hours, minutes, seconds] => (hours, minutes, Some(seconds)),
        _ => return None,
    };
    let part = |text: &str| text.trim().parse::<i32>().ok().map(f64::from);
    let seconds = match seconds {
        Some(seconds) => seconds.trim().parse::<f64>().ok()?,
        None => 0.0,
    };
    let whole = part(minutes)?.mul_add(60.0, part(hours)? * 3600.0) + seconds;
    span(whole).map(|span| span * sign)
}

/// `dt_util.parse_time`: two or more numbers with a colon between them.
pub fn time_of_day(text: &str) -> Option<Time> {
    let mut parts = text.split(':').map(|part| part.trim().parse::<u8>().ok());
    let (hour, minute) = (parts.next()??, parts.next()??);
    let second = match parts.next() {
        Some(second) => second?,
        None => 0,
    };
    Time::from_hms(hour, minute, second).ok()
}

/// `dt_util.parse_date`: `2026-12-24`.
pub fn date(text: &str) -> Option<Date> {
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let is_short = |part: &str| (1..=2).contains(&part.len());
    if parts.next().is_some() || year.len() != 4 || !is_short(month) || !is_short(day) {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    let year = year.parse::<u16>().ok().filter(|year| *year > 0)?;
    Date::from_calendar_date(i32::from(year), month, day.parse().ok()?).ok()
}

/// `dt_util.parse_datetime`: a date, `T` or a space, a time, and perhaps how
/// far it is from UTC. A date alone is its midnight. The signs between the numbers
/// can all be left out, as in a calendar: `20261224T073000`.
pub fn date_time(text: &str) -> Option<(PrimitiveDateTime, Option<UtcOffset>)> {
    let date = |text: &str| match pairs(text)?.as_slice() {
        [century, year, month, day] => date(&format!("{century:02}{year:02}-{month}-{day}")),
        _ => None,
    };
    let date = |text: &str| self::date(text).or_else(|| date(text));
    let Some((day, rest)) = text.split_once(['T', ' ']) else {
        return Some((PrimitiveDateTime::new(date(text)?, Time::MIDNIGHT), None));
    };
    let is_short = !day.contains('-');
    let day = date(day)?;
    let (clock, offset) = if let Some(clock) = rest.strip_suffix('Z') {
        (clock, Some(UtcOffset::UTC))
    } else if let Some(at) = rest.find(['+', '-']) {
        let (clock, offset) = rest.split_at(at);
        (clock, Some(utc_offset(offset)?))
    } else {
        (rest, None)
    };
    (!clock.contains(char::is_whitespace)).then_some(())?;
    let (clock, fraction) = match clock.split_once(['.', ',']) {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (clock, None),
    };
    let (time, has_seconds) = match pairs(clock).as_deref() {
        Some([hour]) => (Time::from_hms(*hour, 0, 0).ok()?, false),
        Some([hour, minute]) if is_short => (Time::from_hms(*hour, *minute, 0).ok()?, false),
        Some([hour, minute, second]) if is_short => {
            (Time::from_hms(*hour, *minute, *second).ok()?, true)
        }
        _ if is_short => return None,
        _ => {
            let colons = clock.matches(':').count();
            (time_of_day(clock).filter(|_| colons <= 2)?, colons == 2)
        }
    };
    let micros = match fraction {
        None => 0,
        Some(fraction) => {
            let is_right = has_seconds && fraction.bytes().all(|b| b.is_ascii_digit());
            (is_right && !fraction.is_empty()).then_some(())?;
            let digits: String = fraction.chars().chain("00000".chars()).take(6).collect();
            digits.parse().ok()?
        }
    };
    let time = time.replace_microsecond(micros).ok()?;
    Some((PrimitiveDateTime::new(day, time), offset))
}

/// The numbers in `text`, which has nothing but digits, two for each: `0730` is
/// 7 and 30.
fn pairs(text: &str) -> Option<Vec<u8>> {
    let is_right = text.len() % 2 == 0 && text.bytes().all(|b| b.is_ascii_digit());
    (is_right && !text.is_empty()).then_some(())?;
    let digits = text.as_bytes().chunks(2);
    let numbers = digits.map(|pair| pair.iter().fold(0, |all, digit| all * 10 + (digit - b'0')));
    Some(numbers.collect())
}

/// `+03:00`, `+0300` or `+03`, and with seconds in a zone of long ago.
fn utc_offset(text: &str) -> Option<UtcOffset> {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits: String = text.get(1..)?.split(':').collect();
    let parts = pairs(&digits).filter(|parts| parts.len() <= 3)?;
    let seconds = [3600, 60, 1].into_iter().zip(parts);
    let seconds: i32 = seconds.map(|(length, part)| length * i32::from(part)).sum();
    let offset = (seconds < 86_400).then_some(sign * seconds)?;
    UtcOffset::from_whole_seconds(offset).ok()
}

/// A number for a state or an attribute, with the point Python gives it.
pub fn real(number: f64) -> Value {
    Value::from(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::{date, datetime, offset};

    /// The values here and below were given to the functions of Home Assistant
    /// on 2026-12-23. Only `1e30` is a whole number there.
    #[test]
    fn a_duration_is_what_it_is_there() {
        for (value, seconds) in [
            (json!("1:30"), Some(5400.0)),
            (json!("0:01:30"), Some(90.0)),
            (json!("0:00:01.5"), Some(1.5)),
            (json!("-0:01:00"), Some(-60.0)),
            (json!("+0:01:00"), Some(60.0)),
            (json!("100:00:00"), Some(360_000.0)),
            (json!(90), Some(90.0)),
            (json!("90"), Some(90.0)),
            (json!("-90"), Some(-90.0)),
            (json!(0.5), Some(0.5)),
            (json!({"minutes": 2, "seconds": 5}), Some(125.0)),
            (json!({"milliseconds": 250}), Some(0.25)),
            (json!({}), None),
            (json!({"weeks": 1}), None),
            (json!("soon"), None),
            (json!("1:2:3:4"), None),
            (json!(null), None),
        ] {
            let read = duration(&value).map(Duration::as_seconds_f64);
            assert_eq!(read, seconds, "{value}");
        }
    }

    #[test]
    fn a_number_is_written_as_python_writes_it() {
        for (number, text) in [
            (20.0, "20.0"),
            (-0.5, "-0.5"),
            (0.0, "0.0"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e16, "1e+16"),
            (123_456_789_012_345_680.0, "1.2345678901234568e+17"),
            (9_999_999_999_999_998.0, "9999999999999998.0"),
            (0.0001, "0.0001"),
            (0.000_01, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (1e100, "1e+100"),
        ] {
            assert_eq!(python(number), text);
        }
    }

    #[test]
    fn a_whole_number_leaves_out_what_is_behind_the_point() {
        for (value, number) in [
            (json!(2.9), Some(2)),
            (json!(-2.9), Some(-2)),
            (json!("12"), Some(12)),
            (json!("2.9"), None),
            (json!(true), Some(1)),
            (json!(1e30), None),
            (json!([]), None),
        ] {
            assert_eq!(whole(&value), number, "{value}");
        }
    }

    #[test]
    fn dates_and_times_are_read() {
        assert_eq!(date("2026-3-5"), Some(date!(2026 - 03 - 05)));
        assert_eq!(date("2026-02-30"), None);
        assert_eq!(date("26-02-03"), None);
        assert_eq!(time_of_day("7:5").map(Time::as_hms), Some((7, 5, 0)));
        assert_eq!(time_of_day("24:00"), None);
        assert_eq!(time_of_day("7"), None);
        for (text, moment, offset) in [
            ("2026-03-05 07:30", datetime!(2026-03-05 7:30), None),
            ("2026-03-05", datetime!(2026-03-05 0:00), None),
            (
                "2026-03-05T07:30:01.25+03:00",
                datetime!(2026-03-05 7:30:01.25),
                Some(offset!(+3)),
            ),
            (
                "2026-03-05T07:30:01Z",
                datetime!(2026-03-05 7:30:01),
                Some(offset!(UTC)),
            ),
            (
                "2026-03-05 07:30-0130",
                datetime!(2026-03-05 7:30),
                Some(offset!(-1:30)),
            ),
        ] {
            assert_eq!(date_time(text), Some((moment, offset)), "{text}");
        }
        for text in ["", "tomorrow", "2026-03-05 25:00", "2026-03-05 07:30+3"] {
            assert_eq!(date_time(text), None, "{text}");
        }
    }
}

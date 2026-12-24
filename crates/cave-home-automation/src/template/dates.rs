// SPDX-License-Identifier: Apache-2.0
//! Dates, times and spans of time in a template, as Python has them.
//!
//! `now()` is a point in time that knows its zone. Added to it, a day is a day
//! on the calendar: the clock shows the same time, also when it has been
//! turned in between. What is read from a text without a zone has none.

use std::cmp::Ordering;
use std::fmt::{self, Write as _};
use std::sync::Arc;

use minijinja::value::{Kwargs, Object, ObjectRepr, Value};
use minijinja::{Error, ErrorKind, State};
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

use super::python::{Given, error};
use super::strftime::strftime;
use crate::clock::Clock;

/// The zone of a point in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// It has none.
    None,
    /// That of the home, in which the clock is this far from UTC then.
    Home(UtcOffset),
    Fixed(UtcOffset),
}

/// `datetime` of Python.
#[derive(Clone)]
pub struct Stamp {
    /// What a clock there shows.
    pub wall: PrimitiveDateTime,
    pub zone: Zone,
    /// That of the home, for a time that is changed.
    clock: Clock,
}

/// `date` of Python.
#[derive(Clone, Copy)]
pub struct Day(pub Date);

/// `time` of Python.
#[derive(Clone, Copy)]
pub struct Hour(pub Time);

/// `timedelta` of Python.
#[derive(Clone, Copy)]
pub struct Span(pub Duration);

impl Stamp {
    /// `moment` as the clock of the home shows it.
    pub fn at_home(moment: OffsetDateTime, clock: &Clock) -> Self {
        let shown = clock.show(moment);
        Self {
            wall: PrimitiveDateTime::new(shown.date(), shown.time()),
            zone: Zone::Home(shown.offset()),
            clock: clock.clone(),
        }
    }

    pub fn utc(moment: OffsetDateTime, clock: &Clock) -> Self {
        Self::fixed(moment.to_offset(UtcOffset::UTC), clock)
    }

    pub fn fixed(moment: OffsetDateTime, clock: &Clock) -> Self {
        Self {
            wall: PrimitiveDateTime::new(moment.date(), moment.time()),
            zone: Zone::Fixed(moment.offset()),
            clock: clock.clone(),
        }
    }

    pub fn without_zone(wall: PrimitiveDateTime, clock: &Clock) -> Self {
        Self {
            wall,
            zone: Zone::None,
            clock: clock.clone(),
        }
    }

    /// `wall` on the clock of the home.
    pub fn of_home(wall: PrimitiveDateTime, clock: &Clock) -> Self {
        Self {
            zone: Zone::Home(clock.offset_at(wall)),
            ..Self::without_zone(wall, clock)
        }
    }

    pub const fn offset(&self) -> Option<UtcOffset> {
        match self.zone {
            Zone::None => None,
            Zone::Home(offset) | Zone::Fixed(offset) => Some(offset),
        }
    }

    /// `CET`, for a time of the home.
    pub fn zone_name(&self) -> Option<String> {
        matches!(self.zone, Zone::Home(_)).then(|| self.clock.zone_name_at(self.moment()))
    }

    /// The point in time. One without a zone is that of the home.
    pub fn moment(&self) -> OffsetDateTime {
        let offset = self.offset();
        let offset = offset.unwrap_or_else(|| self.clock.offset_at(self.wall));
        self.wall.assume_offset(offset)
    }

    pub fn timestamp(&self) -> f64 {
        seconds(Duration::nanoseconds(0) + (self.moment() - OffsetDateTime::UNIX_EPOCH))
    }

    /// The same zone with another time on the clock.
    fn with_wall(&self, wall: PrimitiveDateTime) -> Self {
        match self.zone {
            Zone::Home(_) => Self::of_home(wall, &self.clock),
            zone => Self {
                zone,
                ..Self::without_zone(wall, &self.clock)
            },
        }
    }

    /// Whether the two go by the same clock, so that what it shows is compared.
    fn is_same_zone(&self, other: &Self) -> bool {
        match (self.zone, other.zone) {
            (Zone::None, Zone::None) | (Zone::Home(_), Zone::Home(_)) => true,
            (Zone::Fixed(a), Zone::Fixed(b)) => a == b,
            _ => false,
        }
    }

    /// How long it is from `other` to this.
    pub fn since(&self, other: &Self) -> Result<Duration, Error> {
        if self.is_same_zone(other) {
            return Ok(self.wall - other.wall);
        }
        if self.zone == Zone::None || other.zone == Zone::None {
            return Err(error(
                "a time with a zone and one without do not go together",
            ));
        }
        Ok(self.moment() - other.moment())
    }

    /// `2026-01-14T18:00:10+01:00`, with another sign for the `T`.
    pub fn iso(&self, between: &str) -> String {
        let offset = self.offset().map_or_else(String::new, offset_text);
        format!(
            "{}{between}{}{offset}",
            Day(self.wall.date()),
            Hour(self.wall.time())
        )
    }
}

/// `span` in seconds, with a part of one.
pub fn seconds(span: Duration) -> f64 {
    // As Python calculates it: the microseconds, divided once.
    let microseconds = span.whole_microseconds();
    let whole = i64::try_from(microseconds).unwrap_or(i64::MAX);
    crate::num::i64_to_f64(whole) / 1e6
}

/// `seconds` as a span of time, to the microsecond.
pub fn span_of(seconds: f64) -> Option<Duration> {
    let span = Duration::checked_seconds_f64(seconds)?;
    // To the nearest microsecond, as Python rounds.
    let rest = span.subsec_nanoseconds() % 1000;
    let up = match rest.abs() {
        500.. => 1000 * rest.signum() - rest,
        _ => -rest,
    };
    in_reach(span.checked_add(Duration::nanoseconds(up.into()))?)
}

/// `span`, unless it is longer than one can be in Python, which is some
/// millions of years (`timedelta.max`).
fn in_reach(span: Duration) -> Option<Duration> {
    const DAYS: u64 = 999_999_999;
    (span.whole_days().unsigned_abs() <= DAYS).then_some(span)
}

/// `+01:00`
pub fn offset_text(offset: UtcOffset) -> String {
    let (hours, minutes, seconds) = offset.as_hms();
    let sign = if offset.is_negative() { '-' } else { '+' };
    let mut text = format!("{sign}{:02}:{:02}", hours.abs(), minutes.abs());
    if seconds != 0 {
        let _ = write!(text, ":{:02}", seconds.abs());
    }
    text
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (month, day) = (u8::from(self.0.month()), self.0.day());
        write!(f, "{:04}-{month:02}-{day:02}", self.0.year())
    }
}

impl fmt::Display for Hour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = self.0;
        write!(
            f,
            "{:02}:{:02}:{:02}",
            time.hour(),
            time.minute(),
            time.second()
        )?;
        match time.microsecond() {
            0 => Ok(()),
            part => write!(f, ".{part:06}"),
        }
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.iso(" "))
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (days, rest) = self.days();
        match days {
            0 => {}
            1 | -1 => write!(f, "{days} day, ")?,
            _ => write!(f, "{days} days, ")?,
        }
        let seconds = rest.whole_seconds();
        write!(
            f,
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )?;
        match rest.subsec_microseconds() {
            0 => Ok(()),
            part => write!(f, ".{part:06}"),
        }
    }
}

impl Span {
    /// Whole days, and the rest, which is not negative.
    fn days(self) -> (i64, Duration) {
        let days = self.0.whole_seconds().div_euclid(86_400);
        let days =
            if self.0.whole_seconds().rem_euclid(86_400) == 0 && self.0.subsec_nanoseconds() < 0 {
                days - 1
            } else {
                days
            };
        (days, self.0 - Duration::days(days))
    }
}

macro_rules! shown_as_text {
    ($($kind:ty),*) => {$(
        impl fmt::Debug for $kind {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }
    )*};
}
shown_as_text!(Stamp, Day, Hour, Span);

const fn unknown_method() -> ErrorKind {
    ErrorKind::UnknownMethod
}

fn date_field(date: Date, name: &str) -> Option<Value> {
    Some(match name {
        "year" => Value::from(date.year()),
        "month" => Value::from(u8::from(date.month())),
        "day" => Value::from(date.day()),
        _ => return None,
    })
}

fn time_field(time: Time, name: &str) -> Option<Value> {
    Some(match name {
        "hour" => Value::from(time.hour()),
        "minute" => Value::from(time.minute()),
        "second" => Value::from(time.second()),
        "microsecond" => Value::from(time.microsecond()),
        _ => return None,
    })
}

/// What a date can do, `date` being that of `whole`.
fn date_method(date: Date, whole: &Stamp, method: &str, args: &[Value]) -> Result<Value, Error> {
    let monday = date.weekday().number_days_from_monday();
    Ok(match method {
        "weekday" => Value::from(monday),
        "isoweekday" => Value::from(monday + 1),
        "isocalendar" => {
            let (year, week, _) = date.to_iso_week_date();
            Value::from(vec![
                Value::from(year),
                Value::from(week),
                Value::from(monday + 1),
            ])
        }
        "toordinal" => Value::from(date.to_julian_day() - 1_721_425),
        "strftime" | "__format__" => {
            let format = args.first().and_then(Value::as_str);
            let format = format.ok_or_else(|| error("`strftime` needs a text"))?;
            Value::from(strftime(whole, format))
        }
        _ => return Err(unknown_method().into()),
    })
}

/// The numbers that are given to `replace`, by their place or by their name.
fn replaced(names: &[&'static str], args: &[Value]) -> Result<Vec<Option<u32>>, Error> {
    let (args, by_name) = match args.split_last() {
        Some((last, rest)) if last.is_kwargs() => (rest, Some(Kwargs::try_from(last.clone())?)),
        _ => (args, None),
    };
    let number = |value: &Value| {
        u32::try_from(value.clone()).map_err(|_| error("a part of a time is a number"))
    };
    if let Some(by_name) = &by_name {
        let is_other = |name: &&str| !names.contains(name) && *name != "tzinfo";
        if let Some(other) = by_name.args().find(is_other) {
            return Err(error(format!("a time has no `{other}`")));
        }
    }
    let fields = names.iter().enumerate().map(|(place, name)| {
        let given = || by_name.as_ref()?.get::<Value>(name).ok();
        let given = args.get(place).cloned().or_else(given);
        given.as_ref().map(number).transpose()
    });
    fields.collect()
}

fn too_far<E>(_: E) -> Error {
    error("there is no such time")
}

/// `old` with the parts that are given: year, month and day.
fn date_with(old: Date, parts: &[Option<u32>]) -> Result<Date, Error> {
    let part = |place: usize, old: u8| {
        let new = parts.get(place).copied().flatten();
        new.map_or(Ok(old), |new| u8::try_from(new).map_err(too_far))
    };
    let year = match parts.first().copied().flatten() {
        Some(year) => i32::try_from(year).map_err(too_far)?,
        None => old.year(),
    };
    let month = Month::try_from(part(1, old.month().into())?).map_err(too_far)?;
    Date::from_calendar_date(year, month, part(2, old.day())?).map_err(too_far)
}

/// `old` with the parts that are given: hour, minute, second, microsecond.
fn time_with(old: Time, parts: &[Option<u32>]) -> Result<Time, Error> {
    let part = |place: usize, old: u8| {
        let new = parts.get(place).copied().flatten();
        new.map_or(Ok(old), |new| u8::try_from(new).map_err(too_far))
    };
    let micro = parts
        .get(3)
        .copied()
        .flatten()
        .unwrap_or_else(|| old.microsecond());
    let (hour, minute, second) = (
        part(0, old.hour())?,
        part(1, old.minute())?,
        part(2, old.second())?,
    );
    Time::from_hms_micro(hour, minute, second, micro).map_err(too_far)
}

impl Object for Stamp {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let name = key.as_str()?;
        date_field(self.wall.date(), name)
            .or_else(|| time_field(self.wall.time(), name))
            .or_else(|| {
                let zone = || {
                    self.offset().map_or_else(
                        || Value::from(()),
                        |offset| {
                            Value::from(if offset.is_utc() {
                                "UTC".to_owned()
                            } else {
                                format!("UTC{}", offset_text(offset))
                            })
                        },
                    )
                };
                (name == "tzinfo").then(zone)
            })
    }

    fn call_method(
        self: &Arc<Self>,
        _: &State<'_, '_>,
        method: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        Ok(match method {
            "date" => Value::from_object(Day(self.wall.date())),
            "time" | "timetz" => Value::from_object(Hour(self.wall.time())),
            "timestamp" => Value::from(self.timestamp()),
            "isoformat" => {
                let between = args.first().and_then(Value::as_str).unwrap_or("T");
                Value::from(self.iso(between))
            }
            "utcoffset" => self.offset().map_or_else(
                || Value::from(()),
                |offset| Value::from_object(Span(Duration::seconds(offset.whole_seconds().into()))),
            ),
            "astimezone" if args.is_empty() => {
                Value::from_object(Self::at_home(self.moment(), &self.clock))
            }
            "replace" => {
                let names = [
                    "year",
                    "month",
                    "day",
                    "hour",
                    "minute",
                    "second",
                    "microsecond",
                ];
                let parts = replaced(&names, args)?;
                let date = date_with(self.wall.date(), &parts)?;
                let time = time_with(self.wall.time(), &parts[3..])?;
                let wall = PrimitiveDateTime::new(date, time);
                let takes_zone_away = args
                    .last()
                    .filter(|last| last.is_kwargs())
                    .is_some_and(|last| last.get_attr("tzinfo").is_ok_and(|zone| zone.is_none()));
                Value::from_object(if takes_zone_away {
                    Self::without_zone(wall, &self.clock)
                } else {
                    self.with_wall(wall)
                })
            }
            _ => return date_method(self.wall.date(), self, method, args),
        })
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Object for Day {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        date_field(self.0, key.as_str()?)
    }

    fn call_method(
        self: &Arc<Self>,
        _: &State<'_, '_>,
        method: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        match method {
            "isoformat" => Ok(Value::from(self.to_string())),
            "replace" => {
                let parts = replaced(&["year", "month", "day"], args)?;
                Ok(Value::from_object(Self(date_with(self.0, &parts)?)))
            }
            _ => {
                let midnight = PrimitiveDateTime::new(self.0, Time::MIDNIGHT);
                // Only a zone would need the clock, and there is none.
                let whole = Stamp::without_zone(midnight, &Clock::system());
                date_method(self.0, &whole, method, args)
            }
        }
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Object for Hour {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        time_field(self.0, key.as_str()?)
    }

    fn call_method(
        self: &Arc<Self>,
        _: &State<'_, '_>,
        method: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        match method {
            "isoformat" => Ok(Value::from(self.to_string())),
            "replace" => {
                let parts = replaced(&["hour", "minute", "second", "microsecond"], args)?;
                Ok(Value::from_object(Self(time_with(self.0, &parts)?)))
            }
            "strftime" => {
                let new_year = Date::from_ordinal_date(1900, 1).map_err(too_far)?;
                let whole = PrimitiveDateTime::new(new_year, self.0);
                let whole = Stamp::without_zone(whole, &Clock::system());
                date_method(new_year, &whole, method, args)
            }
            _ => Err(unknown_method().into()),
        }
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Object for Span {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn is_true(self: &Arc<Self>) -> bool {
        !self.0.is_zero()
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let (days, rest) = self.days();
        Some(match key.as_str()? {
            "days" => Value::from(days),
            "seconds" => Value::from(rest.whole_seconds()),
            "microseconds" => Value::from(rest.subsec_microseconds()),
            _ => return None,
        })
    }

    fn call_method(
        self: &Arc<Self>,
        _: &State<'_, '_>,
        method: &str,
        _: &[Value],
    ) -> Result<Value, Error> {
        match method {
            "total_seconds" => Ok(Value::from(seconds(self.0))),
            _ => Err(unknown_method().into()),
        }
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// One of the kinds of this file.
enum Kind<'v> {
    Stamp(&'v Stamp),
    Day(Date),
    Hour(Time),
    Span(Duration),
}

fn kind(value: &Value) -> Option<Kind<'_>> {
    if let Some(stamp) = value.downcast_object_ref::<Stamp>() {
        return Some(Kind::Stamp(stamp));
    }
    if let Some(day) = value.downcast_object_ref::<Day>() {
        return Some(Kind::Day(day.0));
    }
    if let Some(hour) = value.downcast_object_ref::<Hour>() {
        return Some(Kind::Hour(hour.0));
    }
    let span = value.downcast_object_ref::<Span>();
    span.map(|span| Kind::Span(span.0))
}

/// Which of the two comes first; `None` if this file does not know them, or
/// if they have no order.
pub fn order(left: &Value, right: &Value) -> Option<Result<Ordering, Error>> {
    Some(match (kind(left)?, kind(right)?) {
        (Kind::Stamp(a), Kind::Stamp(b)) => a.since(b).map(|span| span.cmp(&Duration::ZERO)),
        (Kind::Day(a), Kind::Day(b)) => Ok(a.cmp(&b)),
        (Kind::Hour(a), Kind::Hour(b)) => Ok(a.cmp(&b)),
        (Kind::Span(a), Kind::Span(b)) => Ok(a.cmp(&b)),
        _ => return None,
    })
}

/// Whether the two are the same; `None` if neither is of this file.
pub fn equal(left: &Value, right: &Value) -> Option<bool> {
    if kind(left).is_none() && kind(right).is_none() {
        return None;
    }
    let order = order(left, right);
    Some(matches!(order, Some(Ok(Ordering::Equal))))
}

/// `left + right` or `left - right`; `None` if it is none of this file.
pub fn added(left: &Value, is_plus: bool, right: &Value) -> Option<Result<Value, Error>> {
    let result = match (kind(left)?, kind(right)?) {
        (Kind::Stamp(a), Kind::Stamp(b)) if !is_plus => {
            a.since(b).map(|span| Value::from_object(Span(span)))
        }
        (Kind::Day(a), Kind::Day(b)) if !is_plus => Ok(Value::from_object(Span(a - b))),
        (Kind::Span(a), Kind::Span(b)) => {
            let sum = if is_plus {
                a.checked_add(b)
            } else {
                a.checked_sub(b)
            };
            sum.and_then(in_reach)
                .map(|sum| Value::from_object(Span(sum)))
                .ok_or_else(|| too_far(()))
        }
        (Kind::Span(_), Kind::Stamp(_) | Kind::Day(_)) if is_plus => {
            return added(right, true, left);
        }
        (Kind::Stamp(at), Kind::Span(span)) => {
            let wall = if is_plus {
                at.wall.checked_add(span)
            } else {
                at.wall.checked_sub(span)
            };
            wall.map(|wall| Value::from_object(at.with_wall(wall)))
                .ok_or_else(|| too_far(()))
        }
        (Kind::Day(day), Kind::Span(span)) => {
            let days = Duration::days(Span(span).days().0);
            let day = if is_plus {
                day.checked_add(days)
            } else {
                day.checked_sub(days)
            };
            day.map(|day| Value::from_object(Day(day)))
                .ok_or_else(|| too_far(()))
        }
        _ => return None,
    };
    Some(result)
}

/// A span of time multiplied or divided; `None` if there is none.
pub fn multiplied(left: &Value, operator: &str, right: &Value) -> Option<Result<Value, Error>> {
    let number = |value: &Value| f64::try_from(value.clone()).ok();
    let as_span = |seconds: f64| {
        let span = span_of(seconds).ok_or_else(|| too_far(()));
        span.map(|span| Value::from_object(Span(span)))
    };
    let (a, b) = match (kind(left), kind(right)) {
        (Some(Kind::Span(a)), Some(Kind::Span(b))) => {
            let (a, b) = (seconds(a), seconds(b));
            if b.abs() <= 0.0 {
                return Some(Err(error("a span of time cannot be divided by 0")));
            }
            return match operator {
                "/" => Some(Ok(Value::from(a / b))),
                "//" => super::python::whole_part((a / b).floor()).map(|n| Ok(Value::from(n))),
                "%" => Some(as_span(b.mul_add(-(a / b).floor(), a))),
                _ => None,
            };
        }
        (Some(Kind::Span(a)), None) => (seconds(a), number(right)?),
        (None, Some(Kind::Span(b))) if operator == "*" => (seconds(b), number(left)?),
        _ => return None,
    };
    match operator {
        "*" => Some(as_span(a * b)),
        "/" | "//" if b.abs() <= 0.0 => Some(Err(error("a span of time cannot be divided by 0"))),
        "/" => Some(as_span(a / b)),
        "//" => Some(as_span((a * 1e6 / b).floor() / 1e6)),
        _ => None,
    }
}

/// The span as long as this one, forward or back.
pub fn negative(value: &Value) -> Option<Value> {
    let span = value.downcast_object_ref::<Span>()?;
    Some(Value::from_object(Span(-span.0)))
}

pub fn absolute(value: &Value) -> Option<Value> {
    let span = value.downcast_object_ref::<Span>()?;
    Some(Value::from_object(Span(span.0.abs())))
}

/// The point in time that is written in `text`, as `parse_datetime` of
/// `homeassistant/util/dt.py` reads it.
pub fn stamp_in(text: &str, clock: &Clock) -> Option<Stamp> {
    let (date, rest) = date_in(text)?;
    if rest.is_empty() {
        let midnight = PrimitiveDateTime::new(date, Time::MIDNIGHT);
        return Some(Stamp::without_zone(midnight, clock));
    }
    let rest = rest.strip_prefix(['T', ' '])?;
    let zone = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(zone);
    let wall = PrimitiveDateTime::new(date, clock_time(time)?);
    let stamp = Stamp::without_zone(wall, clock);
    if zone.is_empty() {
        return Some(stamp);
    }
    let zone = Zone::Fixed(offset_in(zone)?);
    Some(Stamp { zone, ..stamp })
}

/// `2026-01-14` or `20260114` at the beginning of `text`, and what follows.
pub fn date_in(text: &str) -> Option<(Date, &str)> {
    let number = |digits: &str| -> Option<u32> {
        let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse().ok().filter(|_| is_number)
    };
    let year = text.get(..4).and_then(number)?;
    let rest = &text[4..];
    let (month, day, rest) = if let Some(rest) = rest.strip_prefix('-') {
        let (month, rest) = rest.split_once('-')?;
        let digits = rest.bytes().take(2).take_while(u8::is_ascii_digit).count();
        (month, &rest[..digits], &rest[digits..])
    } else {
        (rest.get(..2)?, rest.get(2..4)?, &rest[4..])
    };
    if month.len() > 2 {
        return None;
    }
    let part = |digits: &str| number(digits).and_then(|n| u8::try_from(n).ok());
    let month = Month::try_from(part(month)?).ok()?;
    let date = Date::from_calendar_date(i32::try_from(year).ok()?, month, part(day)?).ok()?;
    Some((date, rest))
}

/// `7:05`, `07:05:30` or `07:05:30.25`.
pub fn clock_time(text: &str) -> Option<Time> {
    let (whole, part) = text.split_once(['.', ',']).unwrap_or((text, ""));
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let micro = format!("{part:0<6.6}").parse::<u32>().ok()?;
    let mut parts = whole.split(':').map(|digits| {
        let is_number = matches!(digits.len(), 1 | 2) && digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse::<u8>().ok().filter(|_| is_number)
    });
    let (hour, minute) = (parts.next()??, parts.next()??);
    let second = parts.next().unwrap_or(Some(0))?;
    if parts.next().is_some() {
        return None;
    }
    Time::from_hms_micro(hour, minute, second, micro).ok()
}

/// `Z`, `+01`, `+0100` or `+01:00`, perhaps with seconds.
pub fn offset_in(text: &str) -> Option<UtcOffset> {
    if text.eq_ignore_ascii_case("z") {
        return Some(UtcOffset::UTC);
    }
    let sign = match text.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits: String = text[1..].chars().filter(|c| *c != ':').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = |part: &str| part.parse::<i32>().ok();
    let (hours, minutes) = match digits.len() {
        2 => (number(&digits)?, 0),
        4 | 6 => (number(&digits[..2])?, number(&digits[2..4])?),
        _ => return None,
    };
    let seconds = if digits.len() == 6 {
        number(&digits[4..])?
    } else {
        0
    };
    UtcOffset::from_whole_seconds(sign * (hours * 3600 + minutes * 60 + seconds)).ok()
}

/// The point in time `seconds` after the beginning of 1970.
pub fn stamp_after(seconds: f64, clock: &Clock) -> Option<Stamp> {
    let moment = OffsetDateTime::UNIX_EPOCH.checked_add(span_of(seconds)?)?;
    Some(Stamp::utc(moment, clock))
}

/// How old something is that began this many seconds ago, in its largest
/// units: `2 hours 5 minutes`.
///
/// # Upstream: `homeassistant/util/dt.py::_get_timestring`
pub fn in_words(span: Duration, units: usize) -> String {
    const YEAR: i64 = 31_536_000;
    const MONTH: i64 = 2_592_000;
    const UNITS: [(&str, i64); 6] = [
        ("year", YEAR),
        ("month", MONTH),
        ("day", 86_400),
        ("hour", 3_600),
        ("minute", 60),
        ("second", 1),
    ];
    // From the middle to the even one.
    let rounded = |left: i64, length: i64| {
        let (whole, rest) = (left / length, left % length);
        whole + i64::from(rest * 2 > length || (rest * 2 == length && whole % 2 == 1))
    };
    let part = i64::from(span.subsec_microseconds());
    let mut left = rounded(span.whole_seconds() * 1_000_000 + part, 1_000_000);
    // The last unit is rounded first, so that 59 minutes and 40 seconds are an
    // hour and not 60 minutes.
    let mut rest = left;
    let mut shown = 0;
    for (_, length) in UNITS {
        if rest < length {
            continue;
        }
        shown += 1;
        if shown == units {
            let months = |left: i64| left % YEAR / MONTH;
            let before = months(left);
            left += rounded(rest, length) * length - rest;
            // Twelve months are five days short of a year, and are one all the same.
            if months(left) >= 12 && (before < 12 || length == MONTH) {
                left += YEAR - left % YEAR;
            }
            break;
        }
        rest %= length;
    }
    let mut words = Vec::new();
    for (name, length) in UNITS {
        if left < length || (units > 0 && words.len() == units) {
            continue;
        }
        let count = if words.len() + 1 == units {
            rounded(left, length)
        } else {
            left / length
        };
        left -= left / length * length;
        let more = if count == 1 { "" } else { "s" };
        words.push(format!("{count} {name}{more}"));
    }
    if words.is_empty() {
        return "0 seconds".to_owned();
    }
    words.join(" ")
}

/// `timedelta(days=1, hours=2)`
pub fn timedelta(given: &Given) -> Result<Value, Error> {
    let mut total = 0.0;
    for (name, length) in [
        ("days", 86_400.0),
        ("seconds", 1.0),
        ("microseconds", 1e-6),
        ("milliseconds", 1e-3),
        ("minutes", 60.0),
        ("hours", 3_600.0),
        ("weeks", 604_800.0),
    ] {
        if let Some(value) = given.get(name) {
            let count = super::python::real(&value).filter(|_| value.as_str().is_none());
            let count = count.ok_or_else(|| error(format!("`{name}` needs a number")))?;
            total = count.mul_add(length, total);
        }
    }
    let span = span_of(total).ok_or_else(|| too_far(()))?;
    Ok(Value::from_object(Span(span)))
}

/// A duration as ISO 8601 or a person writes it: `PT10M`, `1 02:30:00`,
/// `00:10`.
///
/// # Upstream: `homeassistant/util/dt.py::parse_duration`
pub fn duration_in(text: &str) -> Option<Duration> {
    let (sign, body) = text.strip_prefix('-').map_or_else(
        || (1.0, text.strip_prefix('+').unwrap_or(text)),
        |rest| (-1.0, rest),
    );
    if let Some(body) = body.strip_prefix('P') {
        let (days, times) = body.split_once('T').unwrap_or((body, ""));
        let part = |text: &str, units: &[(char, f64)]| -> Option<f64> {
            let (mut rest, mut total) = (text, 0.0);
            for (unit, length) in units {
                if let Some((number, behind)) = rest.split_once(*unit) {
                    total += number.replace(',', ".").parse::<f64>().ok()? * length;
                    rest = behind;
                }
            }
            rest.is_empty().then_some(total)
        };
        let total = part(days, &[('D', 86_400.0)])?
            + part(times, &[('H', 3_600.0), ('M', 60.0), ('S', 1.0)])?;
        return span_of(sign * total);
    }
    let (days, clock) = match text.split_once(' ') {
        Some((days, rest)) => {
            let rest = rest
                .trim_start_matches("days, ")
                .trim_start_matches("day, ");
            (days.parse::<f64>().ok()?, rest)
        }
        None => (0.0, text),
    };
    let (sign, clock) = clock
        .strip_prefix('-')
        .map_or((1.0, clock), |rest| (-1.0, rest));
    let parts: Vec<f64> = clock
        .split(':')
        .map(|part| part.replace(',', ".").parse().ok())
        .collect::<Option<_>>()?;
    let seconds = match parts.as_slice() {
        [seconds] => *seconds,
        [minutes, seconds] => minutes * 60.0 + seconds,
        [hours, minutes, seconds] => hours * 3_600.0 + minutes * 60.0 + seconds,
        _ => return None,
    };
    span_of(days.mul_add(86_400.0, sign * seconds))
}

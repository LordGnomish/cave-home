// SPDX-License-Identifier: Apache-2.0
//! What time it is, and how long ago something was: the functions of
//! `homeassistant/helpers/template/extensions/datetime.py`, by the clock of
//! the home.

use minijinja::value::{Rest, Value};
use minijinja::{Environment, Error};
use time::{Duration, PrimitiveDateTime, Time};

use super::dates::{
    Day, Span, Stamp, clock_time, duration_in, in_words, stamp_after, stamp_in, timedelta,
};
use super::python::{Given, default_for, error, real};
use super::states::{Home, there};
use super::strftime::{strftime, strptime};
use super::{Answer, both, seen};
use crate::clock::Clock;

const DEFAULT_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

fn clock(home: &Home) -> Result<Clock, Error> {
    Ok(there(home)?.clock().clone())
}

/// What the clock shows. The template is asked again every minute.
fn now(home: &Home) -> Result<Stamp, Error> {
    seen::time();
    let clock = clock(home)?;
    Ok(Stamp::at_home(clock.now(), &clock))
}

/// The point in time `value` stands for: a number of seconds, or a text.
fn stamp_of(value: &Value, clock: &Clock) -> Option<Stamp> {
    if let Some(stamp) = value.downcast_object_ref::<Stamp>() {
        return Some(stamp.clone());
    }
    if let Some(seconds) = real(value) {
        return stamp_after(seconds, clock);
    }
    value.as_str().and_then(|text| stamp_in(text, clock))
}

pub fn register(env: &mut Environment<'static>, home: &Home) {
    let of = home.clone();
    env.add_function("now", move || now(&of).map(Value::from_object));
    let of = home.clone();
    env.add_function("utcnow", move || -> Answer {
        seen::time();
        let clock = clock(&of)?;
        Ok(Value::from_object(Stamp::utc(clock.now(), &clock)))
    });
    let of = home.clone();
    let today_at = move |time: Option<Value>| -> Answer {
        let clock = clock(&of)?;
        let today = now(&of)?.wall.date();
        let time = time
            .map(|time| time.to_string())
            .filter(|time| !time.is_empty());
        let time = time.map_or(Ok(Time::MIDNIGHT), |text| {
            let time = clock_time(&text).filter(|time| time.nanosecond() == 0);
            time.ok_or_else(|| error(format!("`{text}` is no time of day")))
        })?;
        let wall = PrimitiveDateTime::new(today, time);
        Ok(Value::from_object(Stamp::of_home(wall, &clock)))
    };
    env.add_function("today_at", today_at.clone());
    env.add_filter("today_at", today_at);
    env.add_function("timedelta", |given: Rest<Value>| {
        let names = &[
            "days",
            "seconds",
            "microseconds",
            "milliseconds",
            "minutes",
            "hours",
            "weeks",
        ];
        timedelta(&Given::new(given, names)?)
    });
    both(env, "as_timedelta", &[], |value, _| {
        let span = value.as_str().and_then(duration_in);
        Ok(span.map_or_else(|| Value::from(()), |span| Value::from_object(Span(span))))
    });

    env.add_test("timedelta", |value: Value| {
        value.downcast_object_ref::<Span>().is_some()
    });
    both(env, "timedelta_string", &["precision"], |value, given| {
        let Some(span) = value.downcast_object_ref::<Span>() else {
            return Ok(value.clone());
        };
        Ok(Value::from(in_words(span.0.abs(), units_in(given))))
    });

    register_readers(env, home);
    register_texts(env, home);
}

/// Points in time out of texts and numbers.
fn register_readers(env: &mut Environment<'static>, home: &Home) {
    let of = home.clone();
    both(env, "as_timestamp", &["default"], move |value, given| {
        let clock = clock(&of)?;
        let read = || Some(stamp_in(value.as_str()?, &clock)?.timestamp());
        let stamp = value.downcast_object_ref::<Stamp>();
        let seconds = stamp.map(Stamp::timestamp);
        let seconds = seconds.or_else(|| real(value).or_else(read));
        seconds.map_or_else(
            || default_for("as_timestamp", value, given),
            |seconds| Ok(Value::from(seconds)),
        )
    });
    let of = home.clone();
    both(env, "as_datetime", &["default"], move |value, given| {
        let clock = clock(&of)?;
        if let Some(day) = value.downcast_object_ref::<Day>() {
            let midnight = PrimitiveDateTime::new(day.0, Time::MIDNIGHT);
            return Ok(Value::from_object(Stamp::without_zone(midnight, &clock)));
        }
        match stamp_of(value, &clock) {
            Some(stamp) => Ok(Value::from_object(stamp)),
            // What it did for texts before there was a default.
            None if value.as_str().is_some() && given.get("default").is_none() => {
                Ok(Value::from(()))
            }
            None => default_for("as_datetime", value, given),
        }
    });
    let of = home.clone();
    both(env, "as_local", &[], move |value, _| {
        let stamp = value.downcast_object_ref::<Stamp>();
        let stamp = stamp.ok_or_else(|| error("`as_local` needs a point in time"))?;
        Ok(Value::from_object(Stamp::at_home(
            stamp.moment(),
            &clock(&of)?,
        )))
    });
    let of = home.clone();
    env.add_function("strptime", move |text: Value, given: Rest<Value>| {
        let given = Given::new(given, &["fmt", "default"])?;
        let format = given.need("strptime", "fmt")?;
        let clock = clock(&of)?;
        let read = text.as_str().zip(format.as_str());
        let stamp = read.and_then(|(text, format)| strptime(text, format, &clock));
        stamp.map_or_else(
            || default_for("strptime", &text, &given),
            |stamp| Ok(Value::from_object(stamp)),
        )
    });
}

/// Points in time as texts.
fn register_texts(env: &mut Environment<'static>, home: &Home) {
    let of = home.clone();
    env.add_filter(
        "timestamp_custom",
        move |value: Value, given: Rest<Value>| {
            let given = Given::new(given, &["date_format", "local", "default"])?;
            let clock = clock(&of)?;
            let Some(stamp) = after(&value, &clock) else {
                return default_for("timestamp_custom", &value, &given);
            };
            let is_local = given.get("local").is_none_or(|local| local.is_true());
            let stamp = if is_local {
                Stamp::at_home(stamp.moment(), &clock)
            } else {
                stamp
            };
            let format = given.get("date_format");
            let format = format
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_FORMAT);
            Ok(Value::from(strftime(&stamp, format)))
        },
    );
    for (name, is_local) in [("timestamp_local", true), ("timestamp_utc", false)] {
        let of = home.clone();
        env.add_filter(name, move |value: Value, given: Rest<Value>| {
            let given = Given::new(given, &["default"])?;
            let clock = clock(&of)?;
            match after(&value, &clock) {
                Some(stamp) if is_local => {
                    Ok(Value::from(Stamp::at_home(stamp.moment(), &clock).iso("T")))
                }
                Some(stamp) => Ok(Value::from(stamp.iso("T"))),
                None => default_for(name, &value, &given),
            }
        });
    }
    for (name, is_until) in [
        ("relative_time", false),
        ("time_since", false),
        ("time_until", true),
    ] {
        let of = home.clone();
        both(env, name, &["precision"], move |value, given| {
            let now = now(&of)?;
            let Some(stamp) = value.downcast_object_ref::<Stamp>() else {
                return Ok(value.clone());
            };
            let span = now.moment() - stamp.moment();
            let span = if is_until { -span } else { span };
            if span < Duration::ZERO {
                return Ok(value.clone());
            }
            Ok(Value::from(in_words(span, units_in(given))))
        });
    }
}

/// How many units a time has in words (`precision`): one if nobody says so, and
/// with 0 all of them.
fn units_in(given: &Given) -> usize {
    let units = given.get("precision");
    let units = units.as_ref().and_then(super::numbers::place);
    units
        .and_then(|units| usize::try_from(units).ok())
        .unwrap_or(1)
}

/// The point in time `value` seconds after the beginning of 1970, if it is a
/// number and not a text with one in it.
fn after(value: &Value, clock: &Clock) -> Option<Stamp> {
    let seconds = real(value).filter(|_| value.as_str().is_none())?;
    stamp_after(seconds, clock)
}

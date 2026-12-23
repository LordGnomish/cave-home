// SPDX-License-Identifier: Apache-2.0
//! `input_datetime`: a date, a time of day, or both.

use super::{Data, Done, Form, Helper, Kind, Saved, Service, attributes, data, given, only};
use crate::value;
use crate::when::{EPOCH, Now, clock, day};
use serde_json::{Value, json};
use time::{Date, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

pub const KIND: Kind = Kind {
    domain: "input_datetime",
    form: Form::Named {
        article: "an",
        settings: &["has_date", "has_time", "initial"],
        read: |block, found| {
            let before = found.problems.len();
            let has_date = block.yes_or_no("has_date", found).unwrap_or(false);
            let has_time = block.yes_or_no("has_time", found).unwrap_or(false);
            if found.problems.len() == before && !has_date && !has_time {
                let what = "it needs `has_date: true`, `has_time: true` or both";
                found.tell(block.line, what);
            }
            let (kind, read): (&str, fn(&str) -> Option<Initial>) = match (has_date, has_time) {
                (true, true) => ("a date and a time like `\"2026-12-24 18:30:00\"`", |text| {
                    value::date_time(text).map(|(shown, offset)| Initial::Both(shown, offset))
                }),
                (true, false) => ("a date like `\"2026-12-24\"`", |text| {
                    value::date(text).map(Initial::Date)
                }),
                _ => ("a time like `\"18:30:00\"`", |text| {
                    value::time_of_day(text).map(Initial::Time)
                }),
            };
            let initial = if found.problems.len() == before {
                block.text("initial", found).filter(|text| !text.is_empty())
            } else {
                None
            };
            let initial = initial.and_then(|text| {
                let initial = read(&text);
                if initial.is_none() {
                    let line = block.get("initial").map_or(block.line, |(line, _)| line);
                    found.tell(
                        line,
                        format!("`initial` has to be {kind}, and `{text}` is not"),
                    );
                }
                initial
            });
            (found.problems.len() == before).then_some(super::Settings::DateTime(Settings {
                has_date,
                has_time,
                initial,
            }))
        },
    },
    services: &[Service {
        name: "set_datetime",
        check: |given_data| {
            only(given_data, &["date", "time", "datetime", "timestamp"])?;
            let text = |read: fn(&str) -> bool| {
                move |value: &Value| value.as_str().filter(|text| read(text)).map(str::to_owned)
            };
            let date = text(|text| value::date(text).is_some());
            let date = given(given_data, "date", "a date like `2026-12-24`", date)?;
            let time = text(|text| value::time_of_day(text).is_some());
            let time = given(given_data, "time", "a time like `18:30:00`", time)?;
            let both = text(|text| value::date_time(text).is_some());
            let both = given(given_data, "datetime", "a date and a time", both)?;
            let stamp = given(given_data, "timestamp", "a number", |value| {
                value::number(value).filter(|stamp| moment(*stamp).is_some())
            })?;
            let ways = [
                date.is_some() || time.is_some(),
                both.is_some(),
                stamp.is_some(),
            ];
            match ways.into_iter().filter(|way| *way).count() {
                0 => return Err("needs a `date`, a `time`, a `datetime` or a `timestamp`".into()),
                1 => {}
                _ => {
                    let what = "takes `date` and `time`, or a `datetime`, or a `timestamp`, and \
                                only one of these";
                    return Err(what.to_owned());
                }
            }
            let given = [
                ("date", date.map(Value::from)),
                ("time", time.map(Value::from)),
                ("datetime", both.map(Value::from)),
                ("timestamp", stamp.map(Value::from)),
            ];
            let given = given
                .into_iter()
                .filter_map(|(name, value)| Some((name, value?)));
            Ok(given.flat_map(|pair| data([pair])).collect())
        },
        answers: false,
    }],
};

/// Seconds since 1970.
fn moment(stamp: f64) -> Option<OffsetDateTime> {
    let nanos = i128::from(value::truncated((stamp * 1e6).round_ties_even())?) * 1000;
    OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()
}

/// What it is after every start.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Initial {
    Both(PrimitiveDateTime, Option<UtcOffset>),
    Date(Date),
    Time(Time),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    has_date: bool,
    has_time: bool,
    /// Without it, it is what it was before.
    initial: Option<Initial>,
}

pub struct DateTime {
    settings: Settings,
    /// What it shows, by the clocks of the home.
    shown: PrimitiveDateTime,
    /// The same as a number of seconds since 1970, or since midnight if it has
    /// no date.
    stamp: f64,
}

impl DateTime {
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            shown: PrimitiveDateTime::new(EPOCH, Time::MIDNIGHT),
            stamp: 0.0,
        }
    }

    fn show(&mut self, shown: PrimitiveDateTime, now: &Now) {
        self.shown = shown;
        let Settings {
            has_date, has_time, ..
        } = self.settings;
        let (date, time) = (shown.date(), shown.time());
        self.stamp = if has_date {
            let time = if has_time { time } else { Time::MIDNIGHT };
            let moment = now.zone.moment(PrimitiveDateTime::new(date, time));
            let whole = OffsetDateTime::UNIX_EPOCH;
            (moment - whole).as_seconds_f64()
        } else {
            let (hour, minute, second) = time.as_hms();
            f64::from(u32::from(hour) * 3600 + u32::from(minute) * 60 + u32::from(second))
        };
    }

    /// The state `text` of before, as far as it says something.
    fn read_before(&self, text: &str, today: Date) -> Option<PrimitiveDateTime> {
        match (self.settings.has_date, self.settings.has_time) {
            (true, true) => value::date_time(text).map(|(shown, _)| shown),
            (true, false) => value::date(text).map(Date::midnight),
            _ => value::time_of_day(text).map(|time| PrimitiveDateTime::new(today, time)),
        }
    }
}

impl Helper for DateTime {
    fn shown(&self) -> Saved {
        let Settings {
            has_date, has_time, ..
        } = self.settings;
        let (date, time) = (self.shown.date(), self.shown.time());
        let time = time.replace_nanosecond(0).unwrap_or(time);
        let mut attributes = attributes([
            ("has_date", json!(has_date)),
            ("has_time", json!(has_time)),
            (
                "timestamp",
                if has_date {
                    json!(self.stamp)
                } else {
                    whole(self.stamp)
                },
            ),
        ]);
        let mut add = |name: &str, value| attributes.insert(name.to_owned(), value);
        if has_date {
            add("year", json!(date.year()));
            add("month", json!(u8::from(date.month())));
            add("day", json!(date.day()));
        }
        if has_time {
            add("hour", json!(time.hour()));
            add("minute", json!(time.minute()));
            add("second", json!(time.second()));
        }
        Saved {
            state: match (has_date, has_time) {
                (true, true) => format!("{} {}", day(date), clock(time)),
                (true, false) => day(date),
                _ => clock(time),
            },
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, now: &Now) -> Done {
        let today = now.today();
        let shown = match self.settings.initial {
            Some(Initial::Both(shown, None)) => shown,
            // By the clocks of the home, as it is a moment of its own.
            Some(Initial::Both(shown, Some(offset))) => {
                let shown = now.zone.show(shown.assume_offset(offset));
                PrimitiveDateTime::new(shown.date(), shown.time())
            }
            Some(Initial::Date(date)) => date.midnight(),
            Some(Initial::Time(time)) => PrimitiveDateTime::new(today, time),
            None => saved
                .and_then(|saved| self.read_before(&saved.state, today))
                .unwrap_or_else(|| today.midnight()),
        };
        self.show(shown, now);
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, now: &Now) -> Done {
        if let super::Settings::DateTime(settings) = settings {
            self.settings = settings.clone();
        }
        self.show(self.shown, now);
        Done::written()
    }

    fn serve(&mut self, _service: &str, given: &Data, now: &Now) -> Result<Done, String> {
        let text = |name| given.get(name).and_then(Value::as_str);
        let (mut date, mut time) = (
            text("date").and_then(value::date),
            text("time").and_then(value::time_of_day),
        );
        if let Some((both, _)) = text("datetime").and_then(value::date_time) {
            // As in Home Assistant, whatever is said about UTC.
            (date, time) = (Some(both.date()), Some(both.time()));
        }
        if let Some(moment) = given
            .get("timestamp")
            .and_then(value::number)
            .and_then(moment)
        {
            let shown = now.zone.show(moment);
            (date, time) = (Some(shown.date()), Some(shown.time()));
        }
        let date = date.filter(|_| self.settings.has_date);
        let time = time.filter(|_| self.settings.has_time);
        if date.is_none() && time.is_none() {
            let what = if self.settings.has_date {
                "date"
            } else {
                "time"
            };
            return Err(format!("it has a {what} only, and none was given"));
        }
        let shown = PrimitiveDateTime::new(
            date.unwrap_or_else(|| self.shown.date()),
            time.unwrap_or_else(|| self.shown.time()),
        );
        self.show(shown, now);
        Ok(Done::written())
    }
}

/// A number of seconds without a point.
fn whole(seconds: f64) -> Value {
    json!(value::truncated(seconds))
}

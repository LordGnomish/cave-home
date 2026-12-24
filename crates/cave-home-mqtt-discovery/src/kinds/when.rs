// SPDX-License-Identifier: Apache-2.0
//! A day, a time of day, or both, that can be set on a device
//! (`components/mqtt/{date,time,datetime}.py` and
//! `components/{date,time,datetime}/__init__.py`).
//!
//! They are read as ISO 8601 writes them. Home Assistant guesses at other forms
//! as well: `01.02.2026` is the second of January there, and a day without a year
//! is one of this year. Here the message is not used then.

use super::{Around, Kind, Look, NOTHING, Told, heard, is_assumed, worded};
use crate::fields::{Fields, Problem, needed};
use crate::moments::{self, Digits, Moment};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use cave_home_hub::Clock;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time};

/// What such a thing is set to.
pub trait Point: Copy + Send + 'static {
    /// What `text` of a device is. `zone` is what the clocks are set to where the
    /// device is, if it says that.
    fn read(text: &str, zone: Option<&Clock>) -> Option<Self>;

    fn of(wish: &Wish) -> Option<Self>;

    /// What the device is told, without a template and in one.
    fn told(self) -> (String, String);

    /// How the home shows it.
    fn shown(self) -> Option<String>;
}

impl Point for Date {
    fn read(text: &str, _zone: Option<&Clock>) -> Option<Self> {
        Some(moments::read(text)?.at.date())
    }

    fn of(wish: &Wish) -> Option<Self> {
        match wish {
            Wish::Date(date) => Some(*date),
            _ => None,
        }
    }

    fn told(self) -> (String, String) {
        let text = moments::write_day(self);
        (text.clone(), text)
    }

    fn shown(self) -> Option<String> {
        Some(moments::write_day(self))
    }
}

impl Point for Time {
    fn read(text: &str, _zone: Option<&Clock>) -> Option<Self> {
        let of_day = moments::read(text).map(|moment| moment.at.time());
        of_day.or_else(|| moments::read_time(text))
    }

    fn of(wish: &Wish) -> Option<Self> {
        match wish {
            Wish::Time(time) => Some(*time),
            _ => None,
        }
    }

    fn told(self) -> (String, String) {
        let text = moments::write_time(self);
        (text.clone(), text)
    }

    fn shown(self) -> Option<String> {
        Some(moments::write_time(self))
    }
}

impl Point for OffsetDateTime {
    /// A device says which zone it means, once or with each message, and not both.
    fn read(text: &str, zone: Option<&Clock>) -> Option<Self> {
        let Moment { at, offset } = moments::read(text)?;
        let moment = match (zone, offset) {
            (None, Some(offset)) => at.assume_offset(offset),
            (Some(clock), None) => when_it_shows(clock, at)?,
            _ => return None,
        };
        // One that the home can show.
        moments::write_utc(moment, Digits::None).map(|_| moment)
    }

    fn of(wish: &Wish) -> Option<Self> {
        match wish {
            Wish::DateTime(moment) => Some(*moment),
            _ => None,
        }
    }

    fn told(self) -> (String, String) {
        let at = PrimitiveDateTime::new(self.date(), self.time());
        let text = moments::write(at, Some(self.offset()), Digits::AsNeeded);
        // As Python writes one that is put into a text.
        let in_template = text.replacen('T', " ", 1);
        (text, in_template)
    }

    fn shown(self) -> Option<String> {
        moments::write_utc(self, Digits::None)
    }
}

/// When `clock` shows `at`: the first time if it does so twice, and when it would
/// have if it is turned past it (`fold=0` in Python).
fn when_it_shows(clock: &Clock, at: PrimitiveDateTime) -> Option<OffsetDateTime> {
    let about = at.assume_utc();
    let offset_at = |moment| clock.show(moment).offset();
    // No zone is a whole day away from UTC, and nobody turns a clock twice in two
    // days.
    let before = offset_at(about.checked_sub(Duration::DAY)?);
    let after = offset_at(about.checked_add(Duration::DAY)?);
    let moments = [before, after].map(|offset| at.assume_offset(offset));
    let shown = moments
        .iter()
        .find(|moment| offset_at(**moment) == moment.offset());
    Some(*shown.unwrap_or(&moments[0]))
}

#[derive(Clone)]
pub struct When<P> {
    command_topic: String,
    command_template: Option<Template>,
    state_topic: Option<String>,
    template: Option<Template>,
    is_assumed: bool,
    zone: Option<Clock>,
    value: Option<P>,
}

impl<P: Point> Kind for When<P> {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let state_topic = fields.heard_on("state_topic")?;
        // Only what has both says one, and one that nobody knows does not count.
        let zone = fields.text("timezone")?.filter(|zone| !zone.is_empty());
        let zone = zone.and_then(|zone| Clock::system().in_zone(&zone).ok());
        Ok(Self {
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template("command_template")?,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            template: fields.template("value_template")?,
            zone,
            value: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        self.value = if text == NOTHING {
            None
        } else {
            Some(P::read(&text, self.zone.as_ref())?)
        };
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.value.and_then(P::shown)).assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let value = P::of(wish).ok_or(AskError::NotSupported)?;
        let (plain, in_template) = value.told();
        let payload = match &self.command_template {
            None => plain,
            template => worded(template.as_ref(), in_template, around, [])?,
        };
        if self.is_assumed {
            self.value = Some(value);
        }
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.value = before.value;
    }
}

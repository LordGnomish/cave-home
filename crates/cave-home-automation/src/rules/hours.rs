// SPDX-License-Identifier: Apache-2.0
//! What a rule says about time: a time of day, days of the week, a pattern
//! of the clock, and for how long something has to last.

use crate::automation::plan::Length;
use crate::clock::{Numbers, Weekday, time_of_day};
use crate::state::valid_entity_id;

use super::cut;
use super::findings::Read;
use super::nearest::nearest;
use super::problem::{Expected, NotYet, ProblemKind};
use super::reader::{Given, Reader, Spot, only_once};
use super::values::{is_hours_or_minutes, milliseconds, number, seconds};
use super::yaml::{Node, Value};

/// The days as Home Assistant calls them (`WEEKDAYS` in `const.py`, release
/// 2026.5.2).
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// And as a person may do.
const DAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

impl Reader<'_> {
    /// A time of day, as it is written, for `field`.
    ///
    /// Without quotes it is the same time. YAML 1.1 reads `17:05` as a number
    /// of seconds, and Home Assistant refuses that, but where only a time of
    /// day can stand a person means one.
    pub(super) fn time_of_day(&mut self, spot: Spot<'_>, field: &'static str) -> Read<String> {
        if is_entity(spot.node) {
            let entity = NotYet::TimeOfEntity { field };
            return Err(self.tell(spot.at, ProblemKind::NotYet(entity)));
        }
        let (text, _) = self.exact(spot, Expected::TimeOfDay)?;
        if time_of_day(text).is_none() {
            return Err(self.wrong(spot, Expected::TimeOfDay));
        }
        Ok(text.trim().to_owned())
    }

    /// One day of the week, or several.
    pub(super) fn weekdays(&mut self, spot: Spot<'_>) -> Read<Vec<Weekday>> {
        Ok(only_once(self.one_or_more(spot, Self::weekday)?))
    }

    fn weekday(&mut self, spot: Spot<'_>) -> Read<Weekday> {
        let (text, _) = self.exact(spot, Expected::Weekday)?;
        let word = text.trim();
        let mut days = WEEKDAYS.into_iter().zip(Weekday::ALL);
        if let Some((_, day)) = days.find(|(name, _)| *name == word) {
            return Ok(day);
        }
        let long = || nearest(word, DAYS).and_then(|day| day.get(..3));
        let problem = ProblemKind::WrongWord {
            field: "weekday",
            word: cut(word),
            words: &WEEKDAYS,
            nearest: nearest(word, WEEKDAYS).or_else(long),
        };
        Err(self.tell(spot.at, problem))
    }

    /// One hand of a `time_pattern` trigger, which can point to the numbers up
    /// to `last`, as it is written.
    pub(super) fn pattern(&mut self, spot: Spot<'_>, last: u8) -> Read<String> {
        let expected = Expected::Pattern { last };
        let (text, plain) = self.exact(spot, expected)?;
        let text = text.trim();
        // `05` is five for every reader of YAML, `010` is eight for some.
        if text.len() > 2 {
            self.has_one_meaning(spot, text, plain)?;
        }
        // The engine takes the `*/5` of cron too, but Home Assistant does not.
        if text.starts_with("*/") || Numbers::of_pattern(text, last).is_none() {
            return Err(self.wrong(spot, expected));
        }
        Ok(text.to_owned())
    }

    /// How long something has to last: the time of `for`, if it is any time.
    pub(super) fn lasting(&mut self, given: &Given<'_>) -> Read<Option<Length>> {
        let field = given.get("for");
        let length = field.map(|field| self.duration(field.into())).transpose()?;
        Ok(length.filter(|length| *length != Length::Milliseconds(0)))
    }

    /// How many milliseconds later than a time something happens, or earlier.
    pub(super) fn offset(&mut self, spot: Spot<'_>) -> Read<i64> {
        let seconds = match &spot.node.value {
            Value::Fields(fields) if !fields.is_empty() => self.seconds(spot, true)?,
            Value::Text { text, plain } => {
                if *plain && is_hours_or_minutes(text.trim_start_matches(['-', '+'])) {
                    let text = cut(text);
                    return Err(self.tell(spot.at, ProblemKind::HoursOrMinutes { text }));
                }
                let (sign, length) = match text.trim().strip_prefix('-') {
                    Some(length) => (-1.0, length),
                    None => (1.0, text.trim().trim_start_matches('+')),
                };
                let length = seconds(length);
                sign * length.ok_or_else(|| self.wrong(spot, Expected::Duration))?
            }
            _ => return Err(self.wrong(spot, Expected::Duration)),
        };
        let length = milliseconds(seconds.abs()).and_then(|length| i64::try_from(length).ok());
        let length = length.ok_or_else(|| self.tell(spot.at, ProblemKind::WaitTooLong))?;
        Ok(if seconds < 0.0 { -length } else { length })
    }
}

/// Whether an entity stands there whose time is meant: its id, or a block
/// with that and with what to add to the time.
fn is_entity(node: &Node) -> bool {
    match &node.value {
        Value::Text { text, .. } => number(text).is_none() && valid_entity_id(text.trim()),
        _ => node.field("entity_id").is_some(),
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What a call says, field by field.
//!
//! Numbers are taken as Home Assistant takes them (`vol.Coerce` in the schemas
//! of the components): also as text, because a file may have them in quotes.
//! Text for a whole number has no point in it, and of a number with one the
//! part behind it is left out. Only `true` and `false` are no numbers here,
//! which Python takes for 1 and 0.

use crate::command::Percent;
use serde_json::{Map, Value};
use std::ops::RangeInclusive;
use std::time::Duration;

/// The fields of a call, by name.
#[derive(Clone, Copy)]
pub struct Fields<'a> {
    values: &'a Map<String, Value>,
    is_checked: bool,
}

impl<'a> Fields<'a> {
    /// Those of a call that nobody has read yet.
    pub const fn new(values: &'a Map<String, Value>) -> Self {
        Self {
            values,
            is_checked: false,
        }
    }

    /// Those of a call that has been checked, and is carried out now.
    pub const fn checked(values: &'a Map<String, Value>) -> Self {
        Self {
            values,
            is_checked: true,
        }
    }

    /// Have the log say `what` is odd about the call and no error. Every call
    /// is read twice, and it is said once.
    pub fn note(self, what: impl FnOnce() -> String) {
        if !self.is_checked {
            tracing::warn!(target: "cave_home_hub", "{}", what());
        }
    }

    /// The one of `names` that is there, with its value. They say the same in
    /// different ways, so more than one is an error.
    pub fn one_of(
        self,
        names: &[&'static str],
    ) -> Result<Option<(&'static str, &'a Value)>, String> {
        let given = names
            .iter()
            .filter_map(|name| Some((*name, self.values.get(*name)?)));
        let given: Vec<_> = given.collect();
        match given.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            [(one, _), (other, _), ..] => Err(format!("takes either `{one}` or `{other}`")),
        }
    }

    pub fn get(self, name: &str) -> Option<&'a Value> {
        self.values.get(name)
    }

    /// The value of `name`, which has to be there.
    pub fn need(self, name: &str) -> Result<&'a Value, String> {
        self.get(name).ok_or_else(|| format!("needs a `{name}`"))
    }
}

/// The number in `value`, the field `name`.
pub fn number(name: &str, value: &Value) -> Result<f64, String> {
    let number = match value {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_f64(),
    };
    number
        .filter(|number| number.is_finite())
        .ok_or_else(|| format!("takes a number for `{name}`"))
}

/// The whole number in `value`, the field `name`.
pub fn whole(name: &str, value: &Value) -> Result<f64, String> {
    if let Some(text) = value.as_str() {
        let is_whole = text.trim().parse::<i128>().is_ok();
        if !is_whole {
            return Err(format!("takes a whole number for `{name}`"));
        }
    }
    number(name, value).map(f64::trunc)
}

/// `value`, the field `name`, if it is in `range`.
pub fn within(name: &str, value: f64, range: RangeInclusive<f64>) -> Result<f64, String> {
    if range.contains(&value) {
        Ok(value)
    } else {
        let (least, most) = (range.start(), range.end());
        Err(format!("takes {least} to {most} for `{name}`"))
    }
}

/// The part of a hundred in `value`, the field `name`.
pub fn percent(name: &str, value: &Value) -> Result<Percent, String> {
    let value = within(name, whole(name, value)?, 0.0..=100.0)?;
    Percent::new(byte(value)).ok_or_else(|| format!("takes 0 to 100 for `{name}`"))
}

/// The seconds in `value`, the field `name`: at least none, and not more than a
/// light and a scene of Home Assistant can have (`VALID_TRANSITION`,
/// `components/light/__init__.py`).
pub fn transition(name: &str, value: &Value) -> Result<Duration, String> {
    let seconds = number(name, value)?.clamp(0.0, 6553.0);
    Ok(Duration::from_secs_f64(seconds))
}

/// Yes or no in `value`, the field `name`, also as a word or a number.
pub fn yes_or_no(name: &str, value: &Value) -> Result<bool, String> {
    let said = match value {
        Value::Bool(said) => Some(*said),
        Value::String(word) => match word.trim().to_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "enable" => Some(true),
            "0" | "false" | "no" | "off" | "disable" => Some(false),
            _ => None,
        },
        Value::Number(number) => number.as_f64().map(|number| number != 0.0),
        _ => None,
    };
    said.ok_or_else(|| format!("takes `true` or `false` for `{name}`"))
}

/// The list in `value`, the field `name`, of as many entries as asked for.
pub fn list<'a, const N: usize>(name: &str, value: &'a Value) -> Result<[&'a Value; N], String> {
    let entries: Option<Vec<&Value>> = value.as_array().map(|list| list.iter().collect());
    entries
        .and_then(|entries| entries.try_into().ok())
        .ok_or_else(|| format!("takes a list of {N} numbers for `{name}`"))
}

/// The text in `value`, the field `name`. A number is text as well.
pub fn text(name: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        _ => Err(format!("takes a text for `{name}`")),
    }
}

/// `value`, which is at least 0, as a byte.
pub fn byte(value: f64) -> u8 {
    (0..=u8::MAX)
        .rev()
        .find(|byte| f64::from(*byte) <= value)
        .unwrap_or_default()
}

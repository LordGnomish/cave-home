// SPDX-License-Identifier: Apache-2.0
//! What a call says, field by field.
//!
//! Numbers and words are taken as Home Assistant takes them (`vol.Coerce` in
//! the schemas of the components, `helpers/config_validation.py`): a number
//! also as text, because a file may have it in quotes. Text for a whole number
//! has no point in it, and of a number with one the part behind it is left out.
//! Only `true` and `false` are no numbers here, which Python takes for 1 and 0.

use crate::Clock;
use crate::command::Percent;
use serde_json::{Map, Value};
use std::ops::RangeInclusive;
use std::time::Duration;

/// The fields of a call, by name.
#[derive(Debug, Clone, Copy)]
pub struct Fields<'a> {
    values: &'a Map<String, Value>,
    clock: &'a Clock,
    is_checked: bool,
}

impl<'a> Fields<'a> {
    /// Those of a call that nobody has read yet, in a home with this `clock`.
    pub(crate) const fn new(values: &'a Map<String, Value>, clock: &'a Clock) -> Self {
        Self {
            values,
            clock,
            is_checked: false,
        }
    }

    /// Those of a call that has been checked, and is carried out now.
    pub(crate) const fn checked(values: &'a Map<String, Value>, clock: &'a Clock) -> Self {
        Self {
            values,
            clock,
            is_checked: true,
        }
    }

    /// Those that are in one field of this call.
    pub(crate) const fn inside(self, values: &'a Map<String, Value>) -> Self {
        Self { values, ..self }
    }

    /// The clock that somebody means who says a time.
    pub(crate) const fn clock(self) -> &'a Clock {
        self.clock
    }

    /// Have the log say `what` is odd about the call and no error. Every call
    /// is read twice, and it is said once.
    pub(crate) fn note(self, what: impl FnOnce() -> String) {
        if !self.is_checked {
            tracing::warn!(target: "cave_home_hub", "{}", what());
        }
    }

    /// The field `name`, if the call has it.
    #[must_use]
    pub fn get(self, name: &'static str) -> Option<Field<'a>> {
        let value = self.values.get(name)?;
        Some(Field { name, value })
    }

    /// The field `name`, which has to be there.
    ///
    /// # Errors
    /// It is not.
    pub fn need(self, name: &'static str) -> Result<Field<'a>, String> {
        self.get(name).ok_or_else(|| format!("needs a `{name}`"))
    }

    /// The one of `names` that is there, if any is.
    ///
    /// # Errors
    /// There are several, which would say the same in different ways.
    pub fn one_of(self, names: &[&'static str]) -> Result<Option<Field<'a>>, String> {
        let mut given = names.iter().filter_map(|name| self.get(name));
        match (given.next(), given.next()) {
            (Some(one), Some(other)) => {
                Err(format!("takes either `{}` or `{}`", one.name, other.name))
            }
            (one, _) => Ok(one),
        }
    }
}

/// One field of a call.
///
/// It is read as what the service needs. If it is something else, the error
/// says so with the name of the field: ``takes a number for `volume` ``.
#[derive(Debug, Clone, Copy)]
pub struct Field<'a> {
    name: &'static str,
    value: &'a Value,
}

impl<'a> Field<'a> {
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// The value as it stands in the call.
    #[must_use]
    pub const fn value(self) -> &'a Value {
        self.value
    }

    /// The error of a value that is none of `what`.
    #[must_use]
    pub fn takes(self, what: &str) -> String {
        format!("takes {what} for `{}`", self.name)
    }

    /// # Errors
    /// It is no number.
    pub fn number(self) -> Result<f64, String> {
        let number = match self.value {
            Value::String(text) => text.trim().parse().ok(),
            value => value.as_f64(),
        };
        number
            .filter(|number: &f64| number.is_finite())
            .ok_or_else(|| self.takes("a number"))
    }

    /// # Errors
    /// It is no number, or not in `range`.
    pub fn number_in(self, range: RangeInclusive<f64>) -> Result<f64, String> {
        let number = self.number()?;
        if range.contains(&number) {
            return Ok(number);
        }
        Err(self.takes(&format!("{} to {}", range.start(), range.end())))
    }

    /// # Errors
    /// It is no number, or text for one that is not whole.
    pub fn whole(self) -> Result<i64, String> {
        if let Some(whole) = self.value.as_i64() {
            return Ok(whole);
        }
        if let Some(text) = self.value.as_str() {
            let whole = text.trim().parse::<i128>();
            let whole = whole.map_err(|_| self.takes("a whole number"))?;
            return Ok(i64::try_from(whole).unwrap_or_else(|_| most(whole > 0)));
        }
        let number = self.number()?.trunc();
        let whole = format!("{number:.0}").parse();
        Ok(whole.unwrap_or_else(|_| most(number > 0.0)))
    }

    /// # Errors
    /// It is no whole number, or not in `range`.
    pub fn whole_in(self, range: RangeInclusive<i64>) -> Result<i64, String> {
        let whole = self.whole()?;
        if range.contains(&whole) {
            return Ok(whole);
        }
        Err(self.takes(&format!("{} to {}", range.start(), range.end())))
    }

    /// # Errors
    /// It is no whole number from 0 to 100.
    pub fn percent(self) -> Result<Percent, String> {
        let percent = u8::try_from(self.whole_in(0..=100)?).ok();
        percent
            .and_then(Percent::new)
            .ok_or_else(|| self.takes("0 to 100"))
    }

    /// The text, also of a number.
    ///
    /// # Errors
    /// It is neither.
    pub fn text(self) -> Result<String, String> {
        match self.value {
            Value::String(text) => Ok(text.clone()),
            Value::Number(number) => Ok(number.to_string()),
            _ => Err(self.takes("a text")),
        }
    }

    /// Yes or no, also as one of the words `yes`, `on`, `enable`, `no`, `off`
    /// and `disable`, or as a number.
    ///
    /// # Errors
    /// It is none of that.
    pub fn yes_or_no(self) -> Result<bool, String> {
        let said = match self.value {
            Value::Bool(said) => Some(*said),
            Value::String(word) => match word.trim().to_lowercase().as_str() {
                "1" | "true" | "yes" | "on" | "enable" => Some(true),
                "0" | "false" | "no" | "off" | "disable" => Some(false),
                _ => None,
            },
            Value::Number(number) => number.as_f64().map(|number| number != 0.0),
            _ => None,
        };
        said.ok_or_else(|| self.takes("`true` or `false`"))
    }

    /// How long something is: a number of seconds, `"01:30"` for hours and
    /// minutes, `"00:01:30"` with seconds, or `days`, `hours`, `minutes`,
    /// `seconds` and `milliseconds`.
    ///
    /// # Errors
    /// It is none of that, or less than nothing.
    pub fn duration(self) -> Result<Duration, String> {
        let seconds = match self.value {
            Value::Object(parts) => seconds_of_parts(parts),
            Value::String(text) if text.contains(':') => seconds_by_the_clock(text),
            _ => self.number().ok(),
        };
        let duration = seconds.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
        duration.ok_or_else(|| self.takes("seconds, or a time like `00:01:30`,"))
    }

    /// The entries of a list of `N` numbers, each under the name of the field
    /// and still to be read.
    ///
    /// # Errors
    /// It is no list, or one with more or fewer.
    pub(crate) fn numbers<const N: usize>(self) -> Result<[Self; N], String> {
        let name = self.name;
        let entries = self.value.as_array().map(|list| {
            let entries = list.iter().map(|value| Self { name, value });
            entries.collect::<Vec<_>>()
        });
        entries
            .and_then(|entries| entries.try_into().ok())
            .ok_or_else(|| self.takes(&format!("a list of {N} numbers")))
    }
}

/// The largest whole number, or the smallest.
const fn most(is_large: bool) -> i64 {
    if is_large { i64::MAX } else { i64::MIN }
}

/// The seconds in `parts` (`time_period_dict`).
fn seconds_of_parts(parts: &Map<String, Value>) -> Option<f64> {
    let mut all = None;
    for (name, value) in parts {
        let seconds = match name.as_str() {
            "days" => 86400.0,
            "hours" => 3600.0,
            "minutes" => 60.0,
            "seconds" => 1.0,
            "milliseconds" => 0.001,
            _ => return None,
        };
        let part = Field { name: "", value }.number().ok()? * seconds;
        all = Some(all.unwrap_or(0.0) + part);
    }
    all
}

/// The seconds in `text`, hours and minutes and perhaps seconds
/// (`time_period_str`).
fn seconds_by_the_clock(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').map(str::trim).collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [hours, minutes] => (hours, minutes, 0.0),
        [hours, minutes, seconds] => (hours, minutes, seconds.parse::<f64>().ok()?),
        _ => return None,
    };
    let (hours, minutes) = (hours.parse::<u32>().ok()?, minutes.parse::<u32>().ok()?);
    let hours = f64::from(hours) * 3600.0;
    let minutes = f64::from(minutes) * 60.0;
    Some(hours + minutes + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What `read` makes of `value` in the field `x`.
    fn field<'a, T>(
        value: &'a Value,
        read: impl Fn(Field<'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        read(Field { name: "x", value })
    }

    // What Python makes of the same values with `vol.Coerce`, `cv.boolean` and
    // `cv.time_period` was asked there, release 2026.5.2 of Home Assistant.

    #[test]
    fn whole_numbers() {
        for (value, expected) in [
            (json!(7), 7),
            (json!(7.9), 7),
            (json!(-7.9), -7),
            (json!(" 12 "), 12),
            (json!(1e300), i64::MAX),
            (json!(-1e300), i64::MIN),
            (json!("-99999999999999999999"), i64::MIN),
        ] {
            assert_eq!(field(&value, Field::whole), Ok(expected), "{value}");
        }
        for value in [json!("7.9"), json!("seven"), json!(true), json!(null)] {
            assert!(field(&value, Field::whole).is_err(), "{value}");
        }
        let wrong = "takes 1 to 3 for `x`".to_owned();
        assert_eq!(field(&json!(3), |x| x.whole_in(1..=3)), Ok(3));
        assert_eq!(field(&json!(4), |x| x.whole_in(1..=3)), Err(wrong));
        let percent = field(&json!("100"), Field::percent).map(Percent::get);
        assert_eq!(percent, Ok(100));
        assert!(field(&json!(101), Field::percent).is_err());
    }

    #[test]
    fn numbers_and_words() {
        let least_to_most = |x: Field<'_>| x.number_in(-0.5..=1.0);
        assert_eq!(field(&json!("-0.5"), least_to_most), Ok(-0.5));
        assert_eq!(field(&json!(" 7.5 "), Field::number), Ok(7.5));
        let wrong = "takes -0.5 to 1 for `x`".to_owned();
        assert_eq!(field(&json!(1.01), least_to_most), Err(wrong));
        for value in [json!("inf"), json!("nan"), json!([1]), json!(false)] {
            let wrong = "takes a number for `x`".to_owned();
            assert_eq!(field(&value, Field::number), Err(wrong), "{value}");
        }
        for (value, expected) in [
            (json!(true), Some(true)),
            (json!(" On "), Some(true)),
            (json!("enable"), Some(true)),
            (json!("0"), Some(false)),
            (json!("NO"), Some(false)),
            (json!(0.5), Some(true)),
            (json!(0), Some(false)),
            (json!("2"), None),
            (json!(""), None),
            (json!(null), None),
        ] {
            assert_eq!(field(&value, Field::yes_or_no).ok(), expected, "{value}");
        }
        assert_eq!(field(&json!(4.5), Field::text), Ok("4.5".to_owned()));
        assert!(field(&json!(["a"]), Field::text).is_err());
    }

    #[test]
    fn how_long_something_is() {
        for (value, milliseconds) in [
            (json!(90), 90_000),
            (json!("1.5"), 1_500),
            (json!("01:30"), 5_400_000),
            (json!(" 1 : 30 "), 5_400_000),
            (json!("0:0:2.5"), 2_500),
            (json!("00:90:00"), 5_400_000),
            (json!({ "minutes": 1, "seconds": "30" }), 90_000),
            (json!({ "days": 1, "milliseconds": 7 }), 86_400_007),
            (json!({ "hours": 1, "minutes": -30 }), 1_800_000),
            (json!(0), 0),
        ] {
            let expected = Duration::from_millis(milliseconds);
            assert_eq!(field(&value, Field::duration), Ok(expected), "{value}");
        }
        for value in [
            json!(-1),
            json!("-00:01"),
            json!("soon"),
            json!("1:2:3:4"),
            json!("1:x"),
            json!({}),
            json!({ "weeks": 1 }),
            json!(1e300),
            json!([1]),
            json!(null),
        ] {
            let wrong = "takes seconds, or a time like `00:01:30`, for `x`".to_owned();
            assert_eq!(field(&value, Field::duration), Err(wrong), "{value}");
        }
    }

    #[test]
    fn one_field_or_another() {
        let values = json!({ "a": 1, "b": 2 });
        let (empty, clock) = (Map::new(), Clock::system());
        let fields = Fields::new(values.as_object().unwrap_or(&empty), &clock);
        let name = |names| fields.one_of(names).map(|one| one.map(Field::name));
        assert_eq!(name(&["b", "c"]), Ok(Some("b")));
        assert_eq!(name(&["c", "d"]), Ok(None));
        assert_eq!(name(&["b", "a"]), Err("takes either `b` or `a`".to_owned()));
        assert_eq!(fields.need("c").err(), Some("needs a `c`".to_owned()));
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Reading and laying over what a device says.

use serde_json::{Map, Value};
use std::time::Duration;

/// No device sleeps longer than a month. One that says so is waited for as if
/// it were one.
pub const LONGEST_SLEEP: Duration = Duration::from_secs(31 * 24 * 60 * 60);

/// The names and values a device says.
pub type Fields = Map<String, Value>;

/// The value at the end of `path`, `None` if there is none or it is `null`: a
/// device says `null` for something that is not there any more.
pub fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |value, name| value.get(name))
        .filter(|value| !value.is_null())
}

/// The text at the end of `path`, if there is something in it.
pub fn text<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    at(value, path)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub fn number(value: &Value, path: &[&str]) -> Option<f64> {
    at(value, path)?.as_f64()
}

/// Whether the value at the end of `path` is yes: `true`, or a number that is
/// not 0.
pub fn is_yes(value: &Value, path: &[&str]) -> bool {
    at(value, path).is_some_and(|value| {
        value
            .as_bool()
            .unwrap_or_else(|| value.as_f64().is_some_and(|number| number != 0.0))
    })
}

/// About how long `value` is when it is written.
pub fn size(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 4,
        Value::Number(_) => 8,
        Value::String(text) => text.len() + 2,
        Value::Array(list) => list.iter().map(|one| size(one) + 1).sum::<usize>() + 2,
        Value::Object(fields) => size_of(fields),
    }
}

/// The same for fields.
pub fn size_of(fields: &Fields) -> usize {
    let one = |(name, value): (&String, &Value)| name.len() + 4 + size(value);
    fields.iter().map(one).sum::<usize>() + 2
}

/// Lay `news` over `known`: what is not in it stays as it is.
pub fn overlay(known: &mut Fields, news: Fields) {
    for (name, value) in news {
        match (known.get_mut(&name), value) {
            (Some(Value::Object(known)), Value::Object(news)) => overlay(known, news),
            (_, value) => {
                known.insert(name, value);
            }
        }
    }
}

/// `value` as Home Assistant writes the state of a sensor.
pub fn plain(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// The whole number next to `value`, from the middle to the even one, as
/// Python rounds. 0 for what is none.
pub fn whole(value: f64) -> i64 {
    // Written and read, because a cast would say nothing about what is beyond.
    format!("{:.0}", value.round_ties_even())
        .parse()
        .unwrap_or(0)
}

/// The same for a part of a colour, from 0 to 255.
pub fn byte(value: f64) -> u8 {
    u8::try_from(whole(value).clamp(0, 255)).unwrap_or_default()
}

/// `value` divided by a thousand, with every digit it had and without noughts at
/// the end but for one, as Home Assistant 2026.12.3 writes it.
pub fn thousandth(value: f64) -> String {
    let written = Value::from(value).to_string();
    let places = written
        .split_once('.')
        .map_or(0, |(_, places)| places.len());
    let places = places.min(12) + 3;
    let written = format!("{:.places$}", value / 1000.0);
    let short = written.trim_end_matches('0');
    let end = if short.ends_with('.') { "0" } else { "" };
    format!("{short}{end}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(value: Value) -> Fields {
        match value {
            Value::Object(fields) => fields,
            _ => Fields::new(),
        }
    }

    #[test]
    fn news_change_what_they_name_and_nothing_else() {
        let mut known = fields(json!({
            "switch:0": {"output": false, "aenergy": {"total": 1.5, "minute_ts": 60}},
            "wifi": {"rssi": -60}, "gone": 1,
        }));
        overlay(
            &mut known,
            fields(json!({
                "switch:0": {"output": true, "aenergy": {"total": 1.6}},
                "gone": null, "input:0": {"state": true},
            })),
        );
        assert_eq!(
            Value::Object(known),
            json!({
                "switch:0": {"output": true, "aenergy": {"total": 1.6, "minute_ts": 60}},
                "wifi": {"rssi": -60}, "gone": null, "input:0": {"state": true},
            })
        );
    }

    #[test]
    fn a_value_is_read_or_is_not_there() {
        let said = json!({"a": {"b": 2, "no": null, "empty": " ", "yes": true, "off": 0}});
        assert_eq!(number(&said, &["a", "b"]), Some(2.0));
        assert_eq!(at(&said, &["a", "no"]), None);
        assert_eq!(at(&said, &["a", "b", "c"]), None);
        assert_eq!(text(&said, &["a", "empty"]), None);
        let read = ["b", "yes", "off", "no", "empty"].map(|name| is_yes(&said, &["a", name]));
        assert_eq!(read, [true, true, false, false, false]);
    }

    #[test]
    fn watt_hours_become_kilowatt_hours_without_losing_a_digit() {
        assert_eq!(thousandth(1234.567), "1.234567");
        assert_eq!(thousandth(1230.0), "1.23");
        assert_eq!(thousandth(0.0), "0.0");
    }
}

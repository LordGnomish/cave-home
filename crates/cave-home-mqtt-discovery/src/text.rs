// SPDX-License-Identifier: Apache-2.0
//! Values as Python writes them.
//!
//! The devices were made for a program in Python: what one of them expects in
//! a command, and compares with in a template, is `21.0`, `True` or `None`.

use minijinja::Value;
use minijinja::value::ValueKind;
use serde_json::Value as Json;

/// A floating-point number as Python's `repr` has it: the shortest text that
/// is this number, with an exponent below 0.0001 and from 10^16 on.
pub fn float(number: f64) -> String {
    if number.is_nan() {
        return "nan".to_owned();
    }
    if number.is_infinite() {
        return if number > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let size = number.abs();
    if size != 0.0 && !(1e-4..1e16).contains(&size) {
        let text = format!("{number:e}");
        let (digits, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let (sign, exponent) = exponent
            .strip_prefix('-')
            .map_or(('+', exponent), |exponent| ('-', exponent));
        return format!("{digits}e{sign}{exponent:0>2}");
    }
    format!("{number:?}")
}

/// `value` as Python's `str` has it.
pub fn value(value: &Value) -> String {
    match value.as_str() {
        Some(text) => text.to_owned(),
        None if value.is_undefined() => String::new(),
        None => repr(value),
    }
}

/// `value` as Python's `repr` has it: a text is in quotes.
fn repr(value: &Value) -> String {
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => "None".to_owned(),
        ValueKind::Bool => if value.is_true() { "True" } else { "False" }.to_owned(),
        ValueKind::Number if !value.is_integer() => {
            f64::try_from(value.clone()).map_or_else(|_| value.to_string(), float)
        }
        ValueKind::String => quoted(value.as_str().unwrap_or_default()),
        ValueKind::Seq | ValueKind::Iterable => {
            let items: Vec<String> = value
                .try_iter()
                .map(|items| items.map(|item| repr(&item)).collect())
                .unwrap_or_default();
            format!("[{}]", items.join(", "))
        }
        ValueKind::Map => {
            let entries: Vec<String> = value
                .try_iter()
                .map(|keys| {
                    keys.map(|key| {
                        let entry = value.get_item(&key).unwrap_or_default();
                        format!("{}: {}", repr(&key), repr(&entry))
                    })
                    .collect()
                })
                .unwrap_or_default();
            format!("{{{}}}", entries.join(", "))
        }
        _ => value.to_string(),
    }
}

fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut quoted = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            c if c == quote => quoted.extend(['\\', c]),
            c => quoted.push(c),
        }
    }
    quoted.push(quote);
    quoted
}

/// What stands in an announcement where a text is due, `None` where none can
/// be made of it (`string`, `helpers/config_validation.py`).
pub fn json(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Bool(is) => Some(if *is { "True" } else { "False" }.to_owned()),
        Json::Number(number) if number.is_f64() => number.as_f64().map(float),
        Json::Number(number) => Some(number.to_string()),
        Json::Null | Json::Array(_) | Json::Object(_) => None,
    }
}

/// The whole number in `text`, as Python's `int` reads one.
pub fn read_whole(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix('+').unwrap_or(text);
    digits.parse().ok()
}

/// The number in `text`, as Python's `float` reads one.
pub fn read_float(text: &str) -> Option<f64> {
    text.trim().parse().ok()
}

/// `value` without what is behind the point, `None` if that is too large.
pub fn whole(value: f64) -> Option<i64> {
    if value.abs() >= 1e19 {
        return None;
    }
    // The digits are exact, however large it is. There is no -0.
    format!("{:.0}", value.trunc() + 0.0).parse().ok()
}

/// `value` with `digits` behind the point, as Python rounds: what is written
/// there is the number nearest to the real value, the even one of two.
pub fn rounded(value: f64, digits: usize) -> f64 {
    // From 2^52 on there is nothing behind the point.
    if value.abs() >= 4_503_599_627_370_496.0 {
        return value;
    }
    format!("{value:.digits$}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// There is nothing behind the point of a number that large.
    #[test]
    fn a_large_number_is_as_round_as_it_can_be() {
        for (number, digits) in [
            (4_503_599_627_370_497.0, 0),
            (-1e308, 15),
            (f64::INFINITY, 2),
        ] {
            assert_eq!(rounded(number, digits).to_bits(), f64::to_bits(number));
        }
        assert_eq!(whole(9e18), Some(9_000_000_000_000_000_000));
        assert_eq!(whole(1e19), None);
        assert_eq!(whole(-1e300), None);
        assert_eq!(whole(f64::NAN), None);
    }

    #[test]
    fn numbers_are_written_as_python_writes_them() {
        let written = [
            (21.0, "21.0"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e16, "1e+16"),
            (1.5e300, "1.5e+300"),
            (1e15, "1000000000000000.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (-0.0, "-0.0"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
        ];
        for (number, text) in written {
            assert_eq!(float(number), text);
        }
    }

    #[test]
    fn what_is_no_number_has_a_name() {
        assert_eq!(float(f64::INFINITY), "inf");
        assert_eq!(float(f64::NEG_INFINITY), "-inf");
        assert_eq!(float(f64::NAN), "nan");
        assert_eq!(value(&Value::from(())), "None");
        assert_eq!(value(&Value::UNDEFINED), "");
    }

    #[test]
    fn a_half_is_rounded_to_the_even_side_and_an_eighth_is_exact() {
        assert_eq!(float(rounded(2.5, 0)), "2.0");
        assert_eq!(float(rounded(0.125, 2)), "0.12");
        assert_eq!(float(rounded(2.675, 2)), "2.67");
    }

    #[test]
    fn a_whole_number_has_nothing_behind_the_point() {
        assert_eq!(whole(-0.0), Some(0));
        assert_eq!(whole(-3.9), Some(-3));
        assert_eq!(whole(1e18), Some(1_000_000_000_000_000_000));
        assert_eq!(whole(1e19), None);
        assert_eq!(whole(f64::NAN), None);
    }

    #[test]
    fn numbers_are_read_as_python_reads_them() {
        assert_eq!(read_whole(" +7 "), Some(7));
        assert_eq!(read_whole("7.0"), None);
        assert_eq!(read_float(" 1e3"), Some(1000.0));
        assert_eq!(read_float("warm"), None);
    }
}

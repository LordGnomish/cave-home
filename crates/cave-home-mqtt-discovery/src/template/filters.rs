// SPDX-License-Identifier: Apache-2.0
//! What a template can use, as Home Assistant has it
//! (`helpers/template/extensions/type_cast.py`, `math.py`, `functional.py` and
//! `serialization.py`, release 2026.5.2). What is the same in the engine is
//! the engine's.

use super::{MAX_PRODUCT, TO_JSON_SPACED, option};
use crate::text;
use minijinja::value::{Kwargs, Rest, ValueKind};
use minijinja::{Environment, Error, ErrorKind, State, Value, filters, tests};
use std::cmp::Ordering;

/// The most bytes a filter makes.
const MAX_MADE: usize = 1024 * 1024;

/// Have `engine` know everything a template can use.
pub fn add_to(engine: &mut Environment<'static>) {
    add_filters(engine);
    add_functions(engine);
    add_tests(engine);
    engine.set_unknown_method_callback(method);
}

fn add_filters(engine: &mut Environment<'static>) {
    engine.add_filter("abs", filters::abs);
    engine.add_filter(
        "add",
        |value: &Value, more: &Value, default: Option<Value>| {
            calculated(value, more, default, |a, b| a + b)
        },
    );
    engine.add_filter("average", average);
    engine.add_filter("bool", |value: &Value, more: Rest<Value>, named: Kwargs| {
        truth(value, &more, &named)
    });
    engine.add_filter("capitalize", |value: &Value| {
        let text = text::value(value).to_lowercase();
        let mut letters = text.chars();
        letters
            .next()
            .map(|first| first.to_uppercase().chain(letters).collect::<String>())
            .unwrap_or_default()
    });
    for name in ["default", "d"] {
        engine.add_filter(name, |value: &Value, more: Rest<Value>, named: Kwargs| {
            default(value, &more, &named)
        });
    }
    engine.add_filter("dictsort", filters::dictsort);
    engine.add_filter("first", filters::first);
    engine.add_filter(
        "float",
        |value: &Value, more: Rest<Value>, named: Kwargs| float(value, &more, &named),
    );
    engine.add_filter("format", format);
    engine.add_filter("from_json", |text: &str| {
        serde_json::from_str::<serde_json::Value>(text)
            .map(|json| Value::from_serialize(&json))
            .map_err(|_| failed("this is not JSON"))
    });
    engine.add_filter("iif", |value: &Value, more: Rest<Value>| {
        choice(value, &more)
    });
    engine.add_filter("int", |value: &Value, more: Rest<Value>, named: Kwargs| {
        int(value, &more, &named)
    });
    engine.add_filter("is_number", |value: &Value| is_number(value));
    engine.add_filter("items", filters::items);
    engine.add_filter("join", join);
    engine.add_filter("last", filters::last);
    engine.add_filter("length", length);
    engine.add_filter("count", length);
    engine.add_filter("list", filters::list);
    engine.add_filter("lower", |value: &Value| text::value(value).to_lowercase());
    engine.add_filter("map", filters::map);
    engine.add_filter("max", filters::max);
    engine.add_filter("min", filters::min);
    engine.add_filter(
        "multiply",
        |value: &Value, more: &Value, default: Option<Value>| {
            calculated(value, more, default, |a, b| a * b)
        },
    );
    engine.add_filter("reject", filters::reject);
    engine.add_filter(
        "replace",
        |value: &Value, from: &Value, to: &Value, count: Option<usize>| {
            replace(
                &text::value(value),
                &text::value(from),
                &text::value(to),
                count.unwrap_or(usize::MAX),
            )
        },
    );
    engine.add_filter("reverse", filters::reverse);
    engine.add_filter(
        "round",
        |value: &Value, more: Rest<Value>, named: Kwargs| round(value, &more, &named),
    );
    engine.add_filter("select", filters::select);
    engine.add_filter("sort", filters::sort);
    engine.add_filter("split", filters::split);
    engine.add_filter("string", |value: &Value| text::value(value));
    engine.add_filter("sum", filters::sum);
    engine.add_filter("title", |value: &Value| {
        filters::title(text::value(value).into())
    });
    engine.add_filter("to_json", |value: &Value| as_json(value, false));
    engine.add_filter(TO_JSON_SPACED, |value: &Value| as_json(value, true));
    engine.add_filter("trim", |value: &Value| text::value(value).trim().to_owned());
    engine.add_filter("upper", |value: &Value| text::value(value).to_uppercase());
}

fn add_functions(engine: &mut Environment<'static>) {
    engine.add_function("bool", |value: &Value, more: Rest<Value>, named: Kwargs| {
        truth(value, &more, &named)
    });
    engine.add_function(
        "float",
        |value: &Value, more: Rest<Value>, named: Kwargs| float(value, &more, &named),
    );
    engine.add_function("iif", |value: &Value, more: Rest<Value>| {
        choice(value, &more)
    });
    engine.add_function("int", |value: &Value, more: Rest<Value>, named: Kwargs| {
        int(value, &more, &named)
    });
    engine.add_function("is_number", |value: &Value| is_number(value));
    engine.add_function("max", |state: &State, values: Rest<Value>| {
        filters::max(state, all(&values))
    });
    engine.add_function("min", |state: &State, values: Rest<Value>| {
        filters::min(state, all(&values))
    });
    // What `*`, `<` and its relatives have become (`super::check`).
    engine.add_function("_times", times);
    engine.add_function("_less", |a: &Value, b: &Value| {
        Ok::<_, Error>(compare(a, b)?.is_lt())
    });
    engine.add_function("_at_most", |a: &Value, b: &Value| {
        Ok::<_, Error>(compare(a, b)?.is_le())
    });
    engine.add_function("_more", |a: &Value, b: &Value| {
        Ok::<_, Error>(compare(a, b)?.is_gt())
    });
    engine.add_function("_at_least", |a: &Value, b: &Value| {
        Ok::<_, Error>(compare(a, b)?.is_ge())
    });
}

fn add_tests(engine: &mut Environment<'static>) {
    engine.add_test("defined", tests::is_defined);
    engine.add_test("undefined", tests::is_undefined);
    engine.add_test("none", tests::is_none);
    engine.add_test("true", tests::is_true);
    engine.add_test("false", tests::is_false);
    engine.add_test("number", tests::is_number);
    engine.add_test("integer", tests::is_integer);
    engine.add_test("float", tests::is_float);
    engine.add_test("string", tests::is_string);
    engine.add_test("sequence", tests::is_sequence);
    engine.add_test("iterable", tests::is_iterable);
    engine.add_test("mapping", tests::is_mapping);
    engine.add_test("boolean", tests::is_boolean);
    engine.add_test("odd", tests::is_odd);
    engine.add_test("even", tests::is_even);
    engine.add_test("eq", tests::is_eq);
    engine.add_test("ne", tests::is_ne);
    engine.add_test("in", tests::is_in);
    engine.add_test("is_number", |value: &Value| is_number(value));
}

fn failed(what: &'static str) -> Error {
    Error::new(ErrorKind::InvalidOperation, what)
}

fn missing() -> Error {
    Error::from(ErrorKind::UndefinedError)
}

/// `value` as a number, as Python's `float` makes one: a number, a truth
/// value, or a text with a number in it.
fn number(value: &Value) -> Option<f64> {
    match value.kind() {
        ValueKind::String => text::read_float(value.as_str()?),
        ValueKind::Bool => Some(f64::from(u8::from(value.is_true()))),
        ValueKind::Number => f64::try_from(value.clone()).ok(),
        _ => None,
    }
}

fn is_number(value: &Value) -> bool {
    number(value).is_some_and(f64::is_finite)
}

/// `result`, or what a template gives for the case that there is none.
fn or_default(
    value: &Value,
    result: Option<Value>,
    default: Option<Value>,
) -> Result<Value, Error> {
    if value.is_undefined() {
        // Not even the default counts then.
        return Err(missing());
    }
    result
        .or(default)
        .ok_or_else(|| failed("this is no number, and nothing is given in its place"))
}

fn float(value: &Value, arguments: &[Value], named: &Kwargs) -> Result<Value, Error> {
    let default = option(arguments, 0, named, "default")?;
    named.assert_all_used()?;
    or_default(value, number(value).map(Value::from), default)
}

fn int(value: &Value, arguments: &[Value], named: &Kwargs) -> Result<Value, Error> {
    let default = option(arguments, 0, named, "default")?;
    let base = option(arguments, 1, named, "base")?;
    named.assert_all_used()?;
    let base = base.map_or(Some(10), |base| u32::try_from(base).ok());
    let base = base.filter(|base| (2..=36).contains(base));
    let base = base.ok_or_else(|| failed("there are no numbers like that"))?;
    let in_text = |text: &str| {
        let digits = text.trim();
        let digits = match base {
            16 => digits.trim_start_matches("0x").trim_start_matches("0X"),
            8 => digits.trim_start_matches("0o"),
            2 => digits.trim_start_matches("0b"),
            _ => digits,
        };
        i64::from_str_radix(digits, base).ok()
    };
    let whole = match value.as_str() {
        Some(text) => in_text(text).or_else(|| text::whole(number(value)?)),
        None if value.is_integer() => i64::try_from(value.clone()).ok(),
        None => number(value).and_then(text::whole),
    };
    or_default(value, whole.map(Value::from), default)
}

fn truth(value: &Value, arguments: &[Value], named: &Kwargs) -> Result<Value, Error> {
    let default = option(arguments, 0, named, "default")?;
    named.assert_all_used()?;
    let is = match value.kind() {
        ValueKind::Bool => Some(value.is_true()),
        ValueKind::Number => number(value).map(|number| number != 0.0),
        ValueKind::String => match value.as_str().map(|text| text.trim().to_lowercase()) {
            Some(text) if ["1", "true", "yes", "on", "enable"].contains(&&*text) => Some(true),
            Some(text) if ["0", "false", "no", "off", "disable"].contains(&&*text) => Some(false),
            _ => None,
        },
        _ => None,
    };
    or_default(value, is.map(Value::from), default)
}

/// `value | default(default_value, boolean)`.
fn default(value: &Value, arguments: &[Value], named: &Kwargs) -> Result<Value, Error> {
    let other = option(arguments, 0, named, "default_value")?;
    let also_nothing = option(arguments, 1, named, "boolean")?.is_some_and(|is| is.is_true());
    named.assert_all_used()?;
    let is_there = !value.is_undefined() && (!also_nothing || value.is_true());
    Ok(if is_there {
        value.clone()
    } else {
        other.unwrap_or_else(|| Value::from(""))
    })
}

/// `value | round(precision, method, default)`.
fn round(value: &Value, arguments: &[Value], named: &Kwargs) -> Result<Value, Error> {
    let precision = option(arguments, 0, named, "precision")?;
    let method = option(arguments, 1, named, "method")?;
    let default = option(arguments, 2, named, "default")?;
    named.assert_all_used()?;
    let precision = precision.map_or(Ok(0), i32::try_from)?;
    if !(-15..=15).contains(&precision) {
        return Err(failed("so many digits are not possible"));
    }
    let scale = 10_f64.powi(precision);
    let result = number(value)
        .filter(|number| number.is_finite())
        .map(|number| {
            let rounded = match method.as_ref().and_then(|method| method.as_str()) {
                Some("ceil") => (number * scale).ceil() / scale,
                Some("floor") => (number * scale).floor() / scale,
                Some("half") => (number * 2.0).round_ties_even() / 2.0,
                _ => usize::try_from(precision).map_or_else(
                    |_| (number * scale).round_ties_even() / scale,
                    |digits| text::rounded(number, digits),
                ),
            };
            let whole = text::whole(rounded).filter(|_| precision == 0);
            whole.map_or_else(|| Value::from(rounded), Value::from)
        });
    or_default(value, result, default)
}

fn calculated(
    value: &Value,
    more: &Value,
    default: Option<Value>,
    calculate: impl Fn(f64, f64) -> f64,
) -> Result<Value, Error> {
    let more = number(more).ok_or_else(|| failed("this is no number"))?;
    let result = number(value).map(|value| Value::from(calculate(value, more)));
    or_default(value, result, default)
}

fn average(values: &Value) -> Result<f64, Error> {
    let mut sum = 0.0;
    let mut count = 0.0;
    for value in values.try_iter()? {
        sum += number(&value).ok_or_else(|| failed("this is no number"))?;
        count += 1.0;
    }
    if count == 0.0 {
        return Err(failed("there is nothing in it"));
    }
    Ok(sum / count)
}

/// `iif(value, if_true, if_false, if_none)`.
fn choice(value: &Value, choices: &[Value]) -> Value {
    let given = |place: usize| choices.get(place).cloned();
    if value.is_none() {
        if let Some(other) = given(2) {
            return other;
        }
    }
    if value.is_true() {
        given(0).unwrap_or_else(|| Value::from(true))
    } else {
        given(1).unwrap_or_else(|| Value::from(false))
    }
}

fn length(value: &Value) -> Result<usize, Error> {
    if value.is_undefined() {
        return Ok(0);
    }
    value.len().ok_or_else(|| failed("this has no length"))
}

/// The values a function is given: a list, or each by itself.
fn all(values: &[Value]) -> Value {
    match values {
        [only] => only.clone(),
        _ => Value::from(values.to_vec()),
    }
}

/// `a * b`: of two numbers, or a text as often as the number says.
fn times(a: &Value, b: &Value) -> Result<Value, Error> {
    if a.is_undefined() || b.is_undefined() {
        return Err(missing());
    }
    let whole = |value: &Value| {
        let is_whole = value.is_integer() || value.kind() == ValueKind::Bool;
        is_whole
            .then(|| i128::try_from(value.clone()).ok())
            .flatten()
    };
    let numbers = whole(a).zip(whole(b));
    if let Some(product) = numbers.and_then(|(a, b)| a.checked_mul(b)) {
        return Ok(product.into());
    }
    let part = |value: &Value| (value.kind() != ValueKind::String).then(|| number(value));
    if let (Some(a), Some(b)) = (part(a).flatten(), part(b).flatten()) {
        return Ok((a * b).into());
    }
    let (text, count) = match (a.as_str(), b.as_str()) {
        (Some(text), None) => (text, whole(b)),
        (None, Some(text)) => (text, whole(a)),
        _ => return Err(failed("these cannot be multiplied")),
    };
    let count = count.ok_or_else(|| failed("a text is there a whole number of times"))?;
    let count = usize::try_from(count.max(0)).unwrap_or(usize::MAX);
    if text.len().saturating_mul(count) > MAX_PRODUCT {
        return Err(failed("this is too long"));
    }
    Ok(text.repeat(count).into())
}

/// The order of two numbers or two texts.
fn compare(a: &Value, b: &Value) -> Result<Ordering, Error> {
    if a.is_undefined() || b.is_undefined() {
        return Err(missing());
    }
    if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
        return Ok(a.cmp(b));
    }
    let number = |value: &Value| (value.kind() != ValueKind::String).then(|| number(value));
    match (number(a).flatten(), number(b).flatten()) {
        (Some(a), Some(b)) => a.partial_cmp(&b).ok_or_else(|| failed("this is no number")),
        _ => Err(failed("these cannot be compared")),
    }
}

fn join(value: &Value, between: Option<&Value>) -> Result<String, Error> {
    let between = between.map(text::value).unwrap_or_default();
    let mut joined = String::new();
    if value.is_undefined() {
        return Ok(joined);
    }
    for (index, item) in value.try_iter()?.enumerate() {
        if index > 0 {
            joined.push_str(&between);
        }
        joined.push_str(&text::value(&item));
        if joined.len() > MAX_MADE {
            return Err(failed("this is too long"));
        }
    }
    Ok(joined)
}

/// `text` with `to` for the first `count` times `from` is in it.
fn replace(text: &str, from: &str, to: &str, count: usize) -> Result<String, Error> {
    let more = text
        .matches(from)
        .take(count)
        .count()
        .saturating_mul(to.len().saturating_sub(from.len()));
    if text.len().saturating_add(more) > MAX_MADE {
        return Err(failed("this is too long"));
    }
    Ok(text.replacen(from, to, count))
}

/// `'%02x' | format(value)`.
fn format(state: &State, pattern: &Value, values: Rest<Value>) -> Result<Value, Error> {
    let text = pattern.as_str().unwrap_or_default();
    // `%9999d` is ten thousand characters, `%*d` as many as a device likes.
    let mut digits = 0;
    for c in text.chars() {
        digits = if c.is_ascii_digit() { digits + 1 } else { 0 };
        if digits > 2 || c == '*' {
            return Err(failed("this is too long"));
        }
    }
    filters::format(state, pattern, values)
}

/// `value` as JSON, with or without a space behind each comma and colon.
fn as_json(value: &Value, is_spaced: bool) -> Result<String, Error> {
    if value.is_undefined() {
        return Err(missing());
    }
    let json = serde_json::to_value(value).map_err(|_| failed("this cannot be JSON"))?;
    let compact = json.to_string();
    if !is_spaced {
        return Ok(compact);
    }
    let mut spaced = String::with_capacity(compact.len() + compact.len() / 8);
    let (mut is_text, mut is_escaped) = (false, false);
    for c in compact.chars() {
        spaced.push(c);
        if is_text {
            is_text = is_escaped || c != '"';
            is_escaped = !is_escaped && c == '\\';
        } else if c == '"' {
            is_text = true;
        } else if matches!(c, ',' | ':') {
            spaced.push(' ');
        }
    }
    Ok(spaced)
}

/// The methods Python's texts, lists and maps have and those of the engine
/// have not.
fn method(state: &State, value: &Value, name: &str, given: &[Value]) -> Result<Value, Error> {
    let argument = |place: usize| given.get(place).map(text::value);
    if let Some(text) = value.as_str() {
        let same = |text: String| Ok(Value::from(text));
        return match (name, given.len()) {
            ("lower", 0) => same(text.to_lowercase()),
            ("upper", 0) => same(text.to_uppercase()),
            ("strip", 0) => same(text.trim().to_owned()),
            ("strip", 1) => {
                let signs = argument(0).unwrap_or_default();
                same(text.trim_matches(|c| signs.contains(c)).to_owned())
            }
            ("title", 0) => same(filters::title(text.into())),
            ("split", 0) => Ok(text.split_whitespace().map(Value::from).collect()),
            ("split", 1) => match argument(0).unwrap_or_default() {
                empty if empty.is_empty() => Err(failed("there is nothing to split at")),
                sign => Ok(text.split(&sign).map(Value::from).collect()),
            },
            ("startswith", 1) => Ok(text.starts_with(&argument(0).unwrap_or_default()).into()),
            ("endswith", 1) => Ok(text.ends_with(&argument(0).unwrap_or_default()).into()),
            ("replace", 2) => replace(
                text,
                &argument(0).unwrap_or_default(),
                &argument(1).unwrap_or_default(),
                usize::MAX,
            )
            .map(Value::from),
            _ => Err(missing()),
        };
    }
    if value.kind() == ValueKind::Map {
        return match (name, given) {
            ("get", [key]) => {
                let entry = value.get_item(key)?;
                Ok(if entry.is_undefined() {
                    Value::from(())
                } else {
                    entry
                })
            }
            ("get", [key, default]) => {
                let entry = value.get_item(key)?;
                Ok(if entry.is_undefined() {
                    default.clone()
                } else {
                    entry
                })
            }
            ("items", []) => state.apply_filter("items", std::slice::from_ref(value)),
            ("keys", []) => Ok(value.try_iter()?.collect()),
            ("values", []) => value
                .try_iter()?
                .map(|key| value.get_item(&key))
                .collect::<Result<Vec<Value>, Error>>()
                .map(Value::from),
            _ => Err(missing()),
        };
    }
    // What it does not have is as if it were not there.
    Err(missing())
}

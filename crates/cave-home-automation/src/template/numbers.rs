// SPDX-License-Identifier: Apache-2.0
//! Calculating in a template: the functions of
//! `homeassistant/helpers/template/extensions/math.py`.

use std::cmp::Ordering;

use minijinja::value::{Rest, Value, ValueKind};
use minijinja::{Environment, Error};

use super::python::{
    Given, Number, added, default_for, error, is_equal, is_iterable, items, most, order, real,
    whole_part,
};
use super::{Answer, both};

type OfOne = fn(f64) -> f64;
type OfBits = fn(i128, i128) -> i128;
type OfMany = fn(&[Value]) -> Option<Value>;

pub fn register(env: &mut Environment<'static>) {
    for (name, number) in [
        ("pi", std::f64::consts::PI),
        ("tau", std::f64::consts::TAU),
        ("e", std::f64::consts::E),
    ] {
        env.add_global(name, number);
    }
    let of_one: [(&'static str, OfOne); 8] = [
        ("sin", f64::sin),
        ("cos", f64::cos),
        ("tan", f64::tan),
        ("asin", f64::asin),
        ("acos", f64::acos),
        ("atan", f64::atan),
        ("sqrt", f64::sqrt),
        // Only for the way it fails.
        ("float", |number| number),
    ];
    for (name, calculate) in of_one {
        both(env, name, &["default"], move |value, given| {
            let result = real(value).map(|number| (number, calculate(number)));
            // Python has no answer where there is none, instead of `nan`.
            match result.filter(|(number, result)| number.is_nan() || !result.is_nan()) {
                Some((_, result)) => Ok(Value::from(result)),
                None => default_for(name, value, given),
            }
        });
    }
    both(env, "log", &["base", "default"], |value, given| {
        let base = given
            .get("base")
            .map_or(Some(std::f64::consts::E), |base| real(&base));
        let positive = |number: &f64| *number > 0.0;
        // Nothing is a power of 1 but 1.
        let base = base.filter(|base| positive(base) && base.total_cmp(&1.0).is_ne());
        match (real(value).filter(positive), base) {
            (Some(number), Some(base)) => Ok(Value::from(number.log(base))),
            _ => default_for("log", value, given),
        }
    });
    both(env, "add", &["amount", "default"], |value, given| {
        let Some(number) = real(value) else {
            return default_for("add", value, given);
        };
        added(&Value::from(number), "+", &given.need("add", "amount")?)
    });
    both(env, "multiply", &["amount", "default"], |value, given| {
        let amount = given.need("multiply", "amount")?;
        match (real(value), Number::of(&amount)) {
            (Some(number), Some(amount)) => Ok(Value::from(number * amount.real())),
            _ => default_for("multiply", value, given),
        }
    });
    register_limits(env);
    register_many(env);
}

/// Whole numbers bit by bit, and numbers that are brought between two others.
fn register_limits(env: &mut Environment<'static>) {
    let bits: [(&'static str, OfBits); 3] = [
        ("bitwise_and", |a, b| a & b),
        ("bitwise_or", |a, b| a | b),
        ("bitwise_xor", |a, b| a ^ b),
    ];
    for (name, calculate) in bits {
        both(env, name, &["second_value"], move |value, given| {
            let other = given.need(name, "second_value")?;
            match (Number::of(value), Number::of(&other)) {
                (Some(Number::Whole(a)), Some(Number::Whole(b))) => {
                    Ok(Number::Whole(calculate(a, b)).into())
                }
                _ => Err(error(format!("`{name}` needs whole numbers"))),
            }
        });
    }
    both(env, "clamp", &["min_value", "max_value"], |value, given| {
        let [value, least, most] = numbers("clamp", value, given, ["min_value", "max_value"])?;
        // Not `f64::clamp`, which panics if the two are the other way around.
        Ok(Value::from(least.max(most.min(value))))
    });
    both(env, "wrap", &["min_value", "max_value"], |value, given| {
        let [value, least, most] = numbers("wrap", value, given, ["min_value", "max_value"])?;
        let size = most - least;
        if size.abs() <= 0.0 {
            return Ok(Value::from(least));
        }
        let wrapped = rest(value - least, size) + least;
        // A tiny bit below the least is the most by rounding.
        let is_most = size > 0.0 && wrapped >= most;
        Ok(Value::from(if is_most { least } else { wrapped }))
    });
    let names = &["in_min", "in_max", "out_min", "out_max", "steps", "edges"];
    both(env, "remap", names, remap);
    both(env, "atan2", &["x", "default"], |value, given| {
        let (y, x, default) = if is_iterable(value) {
            let pair = items(value)?;
            let part = |place: usize| pair.get(place).cloned().unwrap_or_default();
            (part(0), part(1), given.get("x"))
        } else {
            (
                value.clone(),
                given.need("atan2", "x")?,
                given.get("default"),
            )
        };
        match (real(&y), real(&x)) {
            (Some(y), Some(x)) => Ok(Value::from(y.atan2(x))),
            _ => default.ok_or_else(|| error("`atan2` needs two numbers")),
        }
    });
}

/// What several numbers have in common.
fn register_many(env: &mut Environment<'static>) {
    let of_many: [(&'static str, OfMany); 3] = [
        ("average", average),
        ("median", median),
        ("statistical_mode", mode),
    ];
    for (name, calculate) in of_many {
        let answer = move |given: Rest<Value>| {
            let (all, default) = many(name, given.0)?;
            calculate(&all)
                .or(default)
                .ok_or_else(|| error(format!("`{name}` got no numbers and no default")))
        };
        env.add_function(name, answer);
        env.add_filter(name, answer);
    }
    for (name, wanted) in [("min", Ordering::Less), ("max", Ordering::Greater)] {
        env.add_function(name, move |given: Rest<Value>| match given.0.as_slice() {
            [] => Err(error(format!("`{name}` needs something"))),
            [one] => most(one, wanted),
            all => most(&Value::from(all.to_vec()), wanted),
        });
    }
    env.add_function("int", |value: Value, given: Rest<Value>| {
        super::python::int(&value, &Given::new(given, &["default", "base"])?)
    });
}

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() < f64::EPSILON
}

/// The rest of a division, with the sign of `size`, as `%` of Python.
fn rest(value: f64, size: f64) -> f64 {
    let rest = value % size;
    if rest.abs() > 0.0 && (rest < 0.0) != (size < 0.0) {
        rest + size
    } else {
        rest
    }
}

/// `value` and the arguments `names` as numbers.
fn numbers(
    function: &str,
    value: &Value,
    given: &Given,
    names: [&str; 2],
) -> Result<[f64; 3], Error> {
    let number = |value: &Value| {
        real(value).ok_or_else(|| {
            let kind = value.kind();
            error(format!(
                "`{function}` needs numbers, and not a {kind} like this"
            ))
        })
    };
    Ok([
        number(value)?,
        number(&given.need(function, names[0])?)?,
        number(&given.need(function, names[1])?)?,
    ])
}

fn remap(value: &Value, given: &Given) -> Answer {
    let [value, in_least, in_most] = numbers("remap", value, given, ["in_min", "in_max"])?;
    let [_, out_least, out_most] =
        numbers("remap", &Value::from(0), given, ["out_min", "out_max"])?;
    let size = in_most - in_least;
    let edges = given.get("edges");
    let edges = edges.as_ref().and_then(Value::as_str).unwrap_or("none");
    if size.abs() <= 0.0 && matches!(edges, "wrap" | "mirror") {
        return Err(error("`remap` needs two different limits"));
    }
    let value = match edges {
        "clamp" => in_least.max(in_most.min(value)),
        "wrap" => rest(value - in_least, size) + in_least,
        "mirror" => {
            let offset = value - in_least;
            let period = (offset / size).floor();
            let place = period.mul_add(-size, offset);
            let is_turned = period < 0.0 || rest(period, 2.0) > 0.0;
            in_least + if is_turned { size - place } else { place }
        }
        _ => value,
    };
    let steps = given
        .get("steps")
        .as_ref()
        .and_then(real)
        .unwrap_or(0.0)
        .max(0.0);
    let is_same = is_near(in_least, out_least) && is_near(in_most, out_most);
    if steps <= 0.0 && is_same {
        return Ok(Value::from(value));
    }
    if size.abs() <= 0.0 {
        return Err(error("a number cannot be divided by 0"));
    }
    let mut part = (value - in_least) / size;
    if steps > 0.0 {
        part = (part * steps).round_ties_even() / steps;
    }
    let mapped = part.mul_add(out_most - out_least, out_least);
    let is_kept = edges == "clamp";
    let (low, high) = (out_least.min(out_most), out_least.max(out_most));
    Ok(Value::from(if is_kept {
        low.max(high.min(mapped))
    } else {
        mapped
    }))
}

/// The things a function is about, which are its arguments or stand in the
/// first of them, and the default behind them.
fn many(name: &str, mut given: Vec<Value>) -> Result<(Vec<Value>, Option<Value>), Error> {
    let named = given.last().filter(|last| last.is_kwargs()).cloned();
    if named.is_some() {
        given.pop();
    }
    let named = named.and_then(|named| named.get_attr("default").ok());
    let named = named.filter(|default| !default.is_undefined());
    let first = given
        .first()
        .ok_or_else(|| error(format!("`{name}` needs something")))?;
    if is_iterable(first) {
        return Ok((items(first)?, named.or_else(|| given.get(1).cloned())));
    }
    if given.len() == 1 {
        return Err(error(format!("`{name}` got nothing it could go through")));
    }
    Ok((given, named))
}

fn average(all: &[Value]) -> Option<Value> {
    let numbers: Vec<f64> = all
        .iter()
        .map(|item| Number::of(item).map(Number::real))
        .collect::<Option<_>>()?;
    if numbers.is_empty() {
        return None;
    }
    let count = crate::num::i64_to_f64(i64::try_from(numbers.len()).ok()?);
    Some(Value::from(exact_sum(&numbers) / count))
}

/// The sum without what is lost in between (`math.fsum`).
fn exact_sum(numbers: &[f64]) -> f64 {
    let mut parts: Vec<f64> = Vec::new();
    for number in numbers {
        let mut sum = *number;
        let mut kept = Vec::with_capacity(parts.len() + 1);
        for part in &parts {
            let (large, small) = if sum.abs() < part.abs() {
                (*part, sum)
            } else {
                (sum, *part)
            };
            let high = large + small;
            let low = small - (high - large);
            if low.abs() > 0.0 {
                kept.push(low);
            }
            sum = high;
        }
        kept.push(sum);
        parts = kept;
    }
    parts.iter().sum()
}

fn median(all: &[Value]) -> Option<Value> {
    let mut sorted: Vec<Value> = Vec::with_capacity(all.len());
    for item in all {
        Number::of(item)?;
        let mut place = sorted.len();
        while place > 0 && order("<", item, &sorted[place - 1]).ok()?? == Ordering::Less {
            place -= 1;
        }
        sorted.insert(place, item.clone());
    }
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        return sorted.get(middle).cloned();
    }
    let (a, b) = (sorted.get(middle.checked_sub(1)?)?, sorted.get(middle)?);
    let sum = Number::of(&added(a, "+", b).ok()?)?;
    Some(Value::from(sum.real() / 2.0))
}

/// What is there most often, the first of several.
fn mode(all: &[Value]) -> Option<Value> {
    let mut counts: Vec<(&Value, usize)> = Vec::new();
    for item in all {
        match counts.iter_mut().find(|(known, _)| is_equal(known, item)) {
            Some((_, count)) => *count += 1,
            None => counts.push((item, 1)),
        }
    }
    let most = counts.iter().map(|(_, count)| *count).max()?;
    let first = counts.iter().find(|(_, count)| *count == most)?;
    Some(first.0.clone())
}

/// `1st`, `2nd`, `11th`.
pub fn ordinal(value: &Value) -> Answer {
    let text = value.to_string();
    let last: String = text
        .chars()
        .skip(text.chars().count().saturating_sub(2))
        .collect();
    let last: u32 = last
        .parse()
        .map_err(|_| error("`ordinal` needs a whole number"))?;
    let ending = match (last, last % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    Ok(Value::from(format!("{text}{ending}")))
}

/// The name of the kind of `value` in Python.
pub fn kind_name(value: &Value) -> &'static str {
    use super::dates::{Day, Hour, Span, Stamp};
    match value.kind() {
        ValueKind::Undefined => "LoggingUndefined",
        ValueKind::None => "NoneType",
        ValueKind::Bool => "bool",
        ValueKind::Number if value.is_integer() => "int",
        ValueKind::Number => "float",
        ValueKind::String => "str",
        ValueKind::Map => "dict",
        ValueKind::Seq => "list",
        _ if value.downcast_object_ref::<Stamp>().is_some() => "datetime",
        _ if value.downcast_object_ref::<Day>().is_some() => "date",
        _ if value.downcast_object_ref::<Hour>().is_some() => "time",
        _ if value.downcast_object_ref::<Span>().is_some() => "timedelta",
        ValueKind::Iterable => "generator",
        _ => "TemplateState",
    }
}

/// `value` as a whole number for a place in a list.
pub fn place(value: &Value) -> Option<i64> {
    match Number::of(value)? {
        Number::Whole(whole) => i64::try_from(whole).ok(),
        Number::Real(real) => i64::try_from(whole_part(real)?).ok(),
    }
}

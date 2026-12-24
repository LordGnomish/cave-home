// SPDX-License-Identifier: Apache-2.0
//! What a template can use, as Home Assistant has it
//! (`helpers/template/extensions/type_cast.py`, `math.py`, `functional.py` and
//! `serialization.py`, release 2026.5.2). What is the same in the engine is
//! the engine's.

use super::{MAX_PRODUCT, TO_JSON_SPACED, option};
use crate::text;
use minijinja::value::{Kwargs, Rest, ValueKind};
use minijinja::{Environment, Error, ErrorKind, State, Value, filters, tests};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashSet;

/// The name of how many bytes the filters may add to what the template was
/// given. No template can use it.
pub const GROWTH: &str = "_growth";
/// The name of how many they have added.
const GROWN: &str = "_grown";

/// The name of how many items they have looked at.
const SEEN: &str = "_seen";

/// The most items the filters of a template look at, all of them together, each
/// time it is used.
const MAX_SEEN: usize = 20_000;
/// How many items that are only passed on count as one, and how many bytes of a
/// text.
const PASSED_ON: usize = 16;
const BYTES: usize = 64;

/// What goes to each item of a list: texts with so many bytes, and lists with
/// so many of them.
const MAX_GIVEN: usize = 255;
const MAX_GIVEN_ITEMS: usize = 32;

/// By how many names a list is sorted at most.
const MAX_ORDERS: usize = 4;

fn count_of(value: Option<Value>) -> usize {
    let count = value.and_then(|value| usize::try_from(value).ok());
    count.unwrap_or(0)
}

/// How many bytes the filters may still add.
fn room(state: &State) -> usize {
    count_of(state.lookup(GROWTH)).saturating_sub(count_of(state.get_temp(GROWN)))
}

/// Note that a filter adds so many `bytes`. An error if all of them together add
/// too much.
fn grow(state: &State, bytes: usize) -> Result<(), Error> {
    if bytes > room(state) {
        return Err(failed("this is too long"));
    }
    let grown = count_of(state.get_temp(GROWN)).saturating_add(bytes);
    state.set_temp(GROWN, grown.into());
    Ok(())
}

/// Note that a filter looks at so many `items`, at least at one. An error if all
/// of them together look at too many.
fn see(state: &State, items: usize) -> Result<(), Error> {
    let seen = count_of(state.get_temp(SEEN)).saturating_add(items.max(1));
    if seen > MAX_SEEN {
        return Err(failed("there is too much to look at"));
    }
    state.set_temp(SEEN, seen.into());
    Ok(())
}

/// The same for a text.
fn see_text(state: &State, text: &str) -> Result<(), Error> {
    see(state, text.len() / BYTES)
}

/// The same for what is in `value`, where so many of its items count as one.
fn see_items(state: &State, value: &Value, as_one: usize) -> Result<(), Error> {
    let count = value.as_str().map(str::len).or_else(|| value.len());
    let count = count.unwrap_or_else(|| value.try_iter().map_or(0, Iterator::count));
    see(state, count / as_one)
}

/// The bytes of all texts in `value`, and at least one for each value in it. It
/// ends as soon as that is more than `most`.
fn weight(value: &Value, most: usize) -> usize {
    if let Some(text) = value.as_str() {
        return text.len().max(1);
    }
    let mut weight = 1;
    let mut add = |part: &Value| {
        weight += self::weight(part, most.saturating_sub(weight));
        weight <= most
    };
    let is_map = value.kind() == ValueKind::Map;
    if is_map || matches!(value.kind(), ValueKind::Seq | ValueKind::Iterable) {
        for item in value.try_iter().into_iter().flatten() {
            let entry = is_map.then(|| value.get_item(&item).unwrap_or_default());
            if !add(&item) || !entry.is_none_or(|entry| add(&entry)) {
                break;
            }
        }
    }
    weight
}

/// Whether `value` is short enough to go to every item of a list.
fn is_short(value: &Value) -> bool {
    let is_one = |value: &Value| {
        value.as_str().map_or_else(
            || {
                !matches!(
                    value.kind(),
                    ValueKind::Seq | ValueKind::Map | ValueKind::Iterable
                )
            },
            |text| text.len() <= MAX_GIVEN,
        )
    };
    if !matches!(value.kind(), ValueKind::Seq | ValueKind::Iterable) {
        return is_one(value);
    }
    let mut items = value.try_iter().into_iter().flatten();
    let are_short = items
        .by_ref()
        .take(MAX_GIVEN_ITEMS)
        .all(|item| is_one(&item));
    are_short && items.next().is_none()
}

/// Have `filter` of the engine make something of every item in `value`, with
/// what is `given` for all of them. What it puts in their place counts as added.
fn for_each(
    state: &State,
    value: &Value,
    given: Rest<Value>,
    filter: impl FnOnce(Value, Rest<Value>) -> Result<Vec<Value>, Error>,
) -> Result<Vec<Value>, Error> {
    let are_short = given.iter().all(|value| {
        if !value.is_kwargs() {
            return is_short(value);
        }
        let mut names = value.try_iter().into_iter().flatten();
        names.all(|name| value.get_item(&name).is_ok_and(|value| is_short(&value)))
    });
    if !are_short {
        return Err(failed("this is too long to go to every item"));
    }
    if value.is_undefined() {
        return filter(value.clone(), given);
    }
    let items: Vec<Value> = value.try_iter()?.collect();
    see(state, items.len())?;
    let sum = |items: &[Value], most: usize| {
        let mut sum = 0_usize;
        for item in items {
            sum = sum.saturating_add(weight(item, most.saturating_sub(sum)));
            if sum > most {
                break;
            }
        }
        sum
    };
    let before = sum(&items, usize::MAX);
    see(state, before / BYTES)?;
    let made = filter(Value::from(items), given)?;
    let most = before.saturating_add(room(state));
    grow(state, sum(&made, most).saturating_sub(before))?;
    Ok(made)
}

/// `value` as a text. One that was none is something new.
fn written(state: &State, value: &Value) -> Result<String, Error> {
    let text = text::value(value);
    see_text(state, &text)?;
    if matches!(
        value.kind(),
        ValueKind::Seq | ValueKind::Map | ValueKind::Iterable | ValueKind::Plain
    ) {
        grow(state, text.len())?;
    }
    Ok(text)
}

/// The name of a test, and what it is given.
fn test(given: Rest<Value>) -> Result<(Option<Cow<'static, str>>, Rest<Value>), Error> {
    let mut given = given.0.into_iter();
    let name = given.next().map(|name| {
        let name = name.as_str().map(|name| Cow::Owned(name.to_owned()));
        name.ok_or_else(|| failed("this is not the name of a test"))
    });
    Ok((name.transpose()?, Rest(given.collect())))
}

/// Have `engine` know everything a template can use.
pub fn add_to(engine: &mut Environment<'static>) {
    add_filters(engine);
    add_more_filters(engine);
    add_text_filters(engine);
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
    engine.add_filter("average", |state: &State, value: &Value| {
        see_items(state, value, PASSED_ON)?;
        average(value)
    });
    engine.add_filter("bool", |value: &Value, more: Rest<Value>, named: Kwargs| {
        truth(value, &more, &named)
    });
    engine.add_filter("capitalize", |state: &State, value: &Value| {
        let text = written(state, value)?.to_lowercase();
        let mut letters = text.chars();
        let first = letters.next().map(char::to_uppercase);
        let text = first.into_iter().flatten().chain(letters);
        Ok::<_, Error>(text.collect::<String>())
    });
    for name in ["default", "d"] {
        engine.add_filter(name, |value: &Value, more: Rest<Value>, named: Kwargs| {
            default(value, &more, &named)
        });
    }
    engine.add_filter("dictsort", |state: &State, value: &Value, named: Kwargs| {
        see_items(state, value, 1)?;
        filters::dictsort(value, named)
    });
    engine.add_filter("first", filters::first);
    engine.add_filter(
        "float",
        |value: &Value, more: Rest<Value>, named: Kwargs| float(value, &more, &named),
    );
    engine.add_filter(
        "format",
        |state: &State, pattern: &Value, values: Rest<Value>| format(state, pattern, &values),
    );
    engine.add_filter("from_json", |state: &State, text: &str| {
        see_text(state, text)?;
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
    engine.add_filter("is_defined", |value: &Value| {
        if value.is_undefined() {
            return Err(missing());
        }
        Ok(value.clone())
    });
    engine.add_filter("is_number", |value: &Value| is_number(value));
    engine.add_filter("items", filters::items);
}

fn add_more_filters(engine: &mut Environment<'static>) {
    engine.add_filter("last", filters::last);
    engine.add_filter("length", length);
    engine.add_filter("count", length);
    engine.add_filter("list", |state: &State, value: Value| {
        see_items(state, &value, PASSED_ON)?;
        filters::list(state, value)
    });
    engine.add_filter("map", |state: &State, value: &Value, given: Rest<Value>| {
        for_each(state, value, given, |value, given| {
            filters::map(state, value, given)
        })
    });
    engine.add_filter(
        "max",
        |state: &State, value: Value, more: Rest<Value>, named: Kwargs| {
            let part = option(&more, 1, &named, "attribute")?;
            named.assert_all_used()?;
            see_items(state, &value, PASSED_ON)?;
            match part {
                Some(part) => outermost(&value, &part, Ordering::Greater),
                None => filters::max(state, value),
            }
        },
    );
    engine.add_filter(
        "min",
        |state: &State, value: Value, more: Rest<Value>, named: Kwargs| {
            let part = option(&more, 1, &named, "attribute")?;
            named.assert_all_used()?;
            see_items(state, &value, PASSED_ON)?;
            match part {
                Some(part) => outermost(&value, &part, Ordering::Less),
                None => filters::min(state, value),
            }
        },
    );
    engine.add_filter(
        "multiply",
        |value: &Value, more: &Value, default: Option<Value>| {
            calculated(value, more, default, |a, b| a * b)
        },
    );
    engine.add_filter(
        "reject",
        |state: &State, value: &Value, given: Rest<Value>| {
            for_each(state, value, given, |value, given| {
                let (test, given) = test(given)?;
                filters::reject(state, value, test, given)
            })
        },
    );
    engine.add_filter("reverse", |state: &State, value: &Value| {
        see_items(state, value, PASSED_ON)?;
        filters::reverse(value)
    });
    engine.add_filter(
        "round",
        |value: &Value, more: Rest<Value>, named: Kwargs| round(value, &more, &named),
    );
    engine.add_filter(
        "select",
        |state: &State, value: &Value, given: Rest<Value>| {
            for_each(state, value, given, |value, given| {
                let (test, given) = test(given)?;
                filters::select(state, value, test, given)
            })
        },
    );
    engine.add_filter("sort", |state: &State, value: Value, named: Kwargs| {
        let by = named.peek::<Option<&str>>("attribute")?.unwrap_or_default();
        if by.len() > MAX_GIVEN || by.split(',').count() > MAX_ORDERS {
            return Err(failed("so many names to sort by are not possible"));
        }
        see_items(state, &value, 1)?;
        filters::sort(state, value, named)
    });
    engine.add_filter(
        "sum",
        |state: &State, value: &Value, more: Rest<Value>, named: Kwargs| {
            let part = option(&more, 0, &named, "attribute")?;
            let start = option(&more, 1, &named, "start")?;
            named.assert_all_used()?;
            see_items(state, value, PASSED_ON)?;
            sum(value, part.as_ref(), start)
        },
    );
}

/// Those that make a text.
fn add_text_filters(engine: &mut Environment<'static>) {
    engine.add_filter(
        "join",
        |state: &State, value: &Value, more: Rest<Value>, named: Kwargs| {
            let between = option(&more, 0, &named, "d")?;
            let part = option(&more, 1, &named, "attribute")?;
            named.assert_all_used()?;
            join(state, value, between.as_ref(), part.as_ref())
        },
    );
    engine.add_filter("lower", |state: &State, value: &Value| {
        Ok::<_, Error>(written(state, value)?.to_lowercase())
    });
    engine.add_filter(
        "replace",
        |state: &State, value: &Value, from: &Value, to: &Value, count: Option<usize>| {
            replace(
                state,
                &written(state, value)?,
                &written(state, from)?,
                &written(state, to)?,
                count.unwrap_or(usize::MAX),
            )
        },
    );
    engine.add_filter("string", written);
    engine.add_filter("title", |state: &State, value: &Value| {
        Ok::<_, Error>(filters::title(written(state, value)?.into()))
    });
    engine.add_filter("to_json", |state: &State, value: &Value| {
        as_json(state, value, false)
    });
    engine.add_filter(TO_JSON_SPACED, |state: &State, value: &Value| {
        as_json(state, value, true)
    });
    engine.add_filter(
        "trim",
        |state: &State, value: &Value, more: Rest<Value>, named: Kwargs| {
            let signs = option(&more, 0, &named, "chars")?;
            named.assert_all_used()?;
            let text = written(state, value)?;
            let signs = signs.as_ref().and_then(Value::as_str);
            Ok::<_, Error>(
                signs.map_or_else(|| text.trim().to_owned(), |signs| without(&text, signs)),
            )
        },
    );
    engine.add_filter("upper", |state: &State, value: &Value| {
        Ok::<_, Error>(written(state, value)?.to_uppercase())
    });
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
        let values = all(&values);
        see_items(state, &values, PASSED_ON)?;
        filters::max(state, values)
    });
    engine.add_function("min", |state: &State, values: Rest<Value>| {
        let values = all(&values);
        see_items(state, &values, PASSED_ON)?;
        filters::min(state, values)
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
    for (names, is) in [
        (["gt", "greaterthan", ">"], Ordering::Greater),
        (["lt", "lessthan", "<"], Ordering::Less),
    ] {
        for name in names {
            engine.add_test(name, move |a: &Value, b: &Value| Ok(compare(a, b)? == is));
        }
    }
    engine.add_test("ge", |a: &Value, b: &Value| Ok(compare(a, b)?.is_ge()));
    engine.add_test("le", |a: &Value, b: &Value| Ok(compare(a, b)?.is_le()));
    engine.add_test("equalto", tests::is_eq);
    engine.add_test("==", tests::is_eq);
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
        ValueKind::String => match value.as_str().map(short_word) {
            Some(text) if ["1", "true", "yes", "on", "enable"].contains(&&*text) => Some(true),
            Some(text) if ["0", "false", "no", "off", "disable"].contains(&&*text) => Some(false),
            _ => None,
        },
        _ => None,
    };
    or_default(value, is.map(Value::from), default)
}

/// `text` in small letters, or nothing of one that is no word for yes or no.
fn short_word(text: &str) -> String {
    let text = text.trim();
    if text.len() > 16 {
        return String::new();
    }
    text.to_lowercase()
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

fn whole(value: &Value) -> Option<i128> {
    let is_whole = value.is_integer() || value.kind() == ValueKind::Bool;
    is_whole
        .then(|| i128::try_from(value.clone()).ok())
        .flatten()
}

/// `a * b`: of two numbers, or a text as often as the number says.
fn times(a: &Value, b: &Value) -> Result<Value, Error> {
    if a.is_undefined() || b.is_undefined() {
        return Err(missing());
    }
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

/// What `item` has at `path`: `name`, `name.inside` or a number.
fn part(item: &Value, path: &Value) -> Result<Value, Error> {
    let Some(path) = path.as_str() else {
        return item.get_item(path);
    };
    if path.len() > MAX_GIVEN {
        return Err(failed("so many names are not possible"));
    }
    path.split('.').try_fold(item.clone(), |item, name| {
        name.parse::<usize>().map_or_else(
            |_| item.get_attr(name),
            |place| item.get_item(&Value::from(place)),
        )
    })
}

/// The item in `values` whose `part` is the largest or the smallest one.
fn outermost(values: &Value, path: &Value, is: Ordering) -> Result<Value, Error> {
    let mut found: Option<(Value, Value)> = None;
    for item in values.try_iter()? {
        let own = part(&item, path)?;
        let is_further = match &found {
            Some((_, known)) => compare(&own, known)? == is,
            None => true,
        };
        if is_further {
            found = Some((item, own));
        }
    }
    Ok(found.map_or(Value::UNDEFINED, |(item, _)| item))
}

fn sum(values: &Value, path: Option<&Value>, start: Option<Value>) -> Result<Value, Error> {
    let mut whole = Some(0_i128);
    let mut sum = 0.0;
    let items = values.try_iter()?.map(|item| match path {
        Some(path) => part(&item, path),
        None => Ok(item),
    });
    for item in start.into_iter().map(Ok).chain(items) {
        let item = item?;
        if item.is_undefined() {
            return Err(missing());
        }
        let value = (item.kind() != ValueKind::String).then(|| number(&item));
        sum += value.flatten().ok_or_else(|| failed("this is no number"))?;
        let own = item.is_integer().then(|| i128::try_from(item).ok());
        whole = whole
            .zip(own.flatten())
            .and_then(|(sum, own)| sum.checked_add(own));
    }
    Ok(whole.map_or_else(|| Value::from(sum), Value::from))
}

/// `text` without any of `signs` at its beginning and its end.
fn without(text: &str, signs: &str) -> String {
    let signs: HashSet<char> = signs.chars().collect();
    text.trim_matches(|c| signs.contains(&c)).to_owned()
}

fn join(
    state: &State,
    value: &Value,
    between: Option<&Value>,
    path: Option<&Value>,
) -> Result<String, Error> {
    let between = between.map(|between| written(state, between));
    let between = between.transpose()?.unwrap_or_default();
    let mut joined = String::new();
    if value.is_undefined() {
        return Ok(joined);
    }
    see_items(state, value, 1)?;
    for (index, item) in value.try_iter()?.enumerate() {
        if index > 0 {
            grow(state, between.len())?;
            joined.push_str(&between);
        }
        let item = match path {
            Some(path) => part(&item, path)?,
            None => item,
        };
        let text = written(state, &item)?;
        if item.kind() == ValueKind::Number {
            grow(state, text.len())?;
        }
        joined.push_str(&text);
    }
    Ok(joined)
}

/// `text` with `to` for the first `count` times `from` is in it.
fn replace(state: &State, text: &str, from: &str, to: &str, count: usize) -> Result<String, Error> {
    let times = text.matches(from).take(count).count();
    let more = to.len().saturating_sub(from.len());
    grow(state, times.saturating_mul(more))?;
    Ok(text.replacen(from, to, count))
}

/// `'%02x' | format(value)`.
fn format(state: &State, pattern: &Value, values: &[Value]) -> Result<Value, Error> {
    let text = pattern.as_str().unwrap_or_default();
    // `%9999d` is ten thousand characters, `%*d` as many as a device likes.
    let mut digits = 0;
    for c in text.chars() {
        digits = if c.is_ascii_digit() { digits + 1 } else { 0 };
        if digits > 2 || c == '*' {
            return Err(failed("this is too long"));
        }
    }
    // Python takes what is before the point of a number for `%d`.
    let mut signs = text.split('%').skip(1);
    let mut kinds = Vec::new();
    while let Some(sign) = signs.next() {
        if sign.is_empty() {
            // `%%`, and what stands behind it is text.
            signs.next();
            continue;
        }
        kinds.extend(sign.chars().find(|c| c.is_alphabetic()));
    }
    let values = values.iter().enumerate().map(|(place, value)| {
        let is_whole = matches!(kinds.get(place), Some('d' | 'i' | 'u'));
        let is_number = matches!(value.kind(), ValueKind::Number | ValueKind::Bool);
        let number = number(value).filter(|_| is_whole && is_number && !value.is_integer());
        let whole = number.and_then(text::whole);
        whole.map_or_else(|| value.clone(), Value::from)
    });
    let made = filters::format(state, pattern, Rest(values.collect()))?;
    grow(state, made.as_str().map_or(0, str::len))?;
    Ok(made)
}

/// `value` as JSON, with or without a space behind each comma and colon.
fn as_json(state: &State, value: &Value, is_spaced: bool) -> Result<String, Error> {
    if value.is_undefined() {
        return Err(missing());
    }
    let json = serde_json::to_value(value).map_err(|_| failed("this cannot be JSON"))?;
    let compact = json.to_string();
    see_text(state, &compact)?;
    let before = value.as_str().map_or(0, str::len);
    grow(state, compact.len().saturating_sub(before))?;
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
    let argument = |place: usize| {
        let given = given.get(place).map(|value| written(state, value));
        given.unwrap_or_else(|| Ok(String::new()))
    };
    if let Some(text) = value.as_str() {
        see_text(state, text)?;
        let same = |text: String| Ok(Value::from(text));
        return match (name, given.len()) {
            ("lower", 0) => same(text.to_lowercase()),
            ("upper", 0) => same(text.to_uppercase()),
            ("strip", 0) => same(text.trim().to_owned()),
            ("strip", 1) => same(without(text, &argument(0)?)),
            ("title", 0) => same(filters::title(text.into())),
            ("split", 0) => Ok(text.split_whitespace().map(Value::from).collect()),
            ("split", 1) => match argument(0)? {
                empty if empty.is_empty() => Err(failed("there is nothing to split at")),
                sign => Ok(text.split(&sign).map(Value::from).collect()),
            },
            ("split", 2) => match (argument(0)?, whole(&given[1])) {
                (sign, Some(count)) if !sign.is_empty() => Ok(usize::try_from(count).map_or_else(
                    |_| text.split(&sign).map(Value::from).collect(),
                    |count| {
                        let parts = text.splitn(count.saturating_add(1), &sign);
                        parts.map(Value::from).collect()
                    },
                )),
                _ => Err(failed("there is nothing to split at")),
            },
            ("startswith", 1) => Ok(text.starts_with(&argument(0)?).into()),
            ("endswith", 1) => Ok(text.ends_with(&argument(0)?).into()),
            ("replace", 2) => {
                replace(state, text, &argument(0)?, &argument(1)?, usize::MAX).map(Value::from)
            }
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

#[cfg(test)]
mod weights {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_weight_is_that_of_all_texts_and_values() {
        let of = |json: serde_json::Value, most| weight(&Value::from_serialize(json), most);
        for (json, expected) in [
            (json!("abc"), 3),
            (json!(""), 1),
            (json!(1234), 1),
            (json!([]), 1),
            (json!(["ab", [1, ""]]), 6),
            (json!({ "a": "bcd", "ef": [1] }), 9),
        ] {
            assert_eq!(of(json.clone(), usize::MAX), expected, "{json}");
        }
        // It ends when it is too much.
        assert_eq!(of(json!(vec![1; 100]), 5), 6);
        assert_eq!(of(json!([vec![1; 100], vec![1; 100]]), 5), 6);
    }
}

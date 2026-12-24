// SPDX-License-Identifier: Apache-2.0
//! Lists, blocks of names with values, texts and choices in a template: the
//! functions of `homeassistant/helpers/template/extensions/{collection,
//! functional,serialization,type_cast,regex}.py`, and the filters of Jinja
//! that the engine does not have.

use std::fmt::Write as _;

use fancy_regex::{Captures, Regex, RegexBuilder};
use minijinja::value::{Rest, Value, ValueKind};
use minijinja::{Environment, Error};
use serde_json::Value as Json;

use super::numbers::{kind_name, ordinal, place};
use super::python::{Given, Number, default_for, error, is_equal, is_in, is_iterable, items, real};
use super::value::{printed, to_json};
use super::{Answer, both, text, work};

/// Steps a search may take in a text before it is given up.
const LONGEST_SEARCH: usize = 1_000_000;

/// Steps a pattern in a template may be made of at most. A group in it can call
/// itself, and each call is written out in full.
const LARGEST_PATTERN: usize = 100_000;

type OfTwo = fn(&[Value], &[Value]) -> Vec<Value>;

pub fn register(env: &mut Environment<'static>) {
    both(env, "bool", &["default"], |value, given| {
        boolean(value).map_or_else(|| default_for("bool", value, given), |yes| Ok(yes.into()))
    });
    both(
        env,
        "iif",
        &["if_true", "if_false", "if_none"],
        |value, given| {
            let or =
                |name: &str, other: bool| given.get(name).unwrap_or_else(|| Value::from(other));
            if let Some(none) = given.get("if_none").filter(|_| value.is_none()) {
                return Ok(none);
            }
            Ok(if value.is_true() {
                or("if_true", true)
            } else {
                or("if_false", false)
            })
        },
    );
    both(env, "typeof", &[], |value, _| Ok(kind_name(value).into()));
    both(env, "flatten", &["levels"], |value, given| {
        let levels = given.get("levels").as_ref().and_then(place);
        let mut flat = Vec::new();
        flatten(value, levels, 0, &mut flat)?;
        Ok(flat.into())
    });
    let sets: [(&'static str, OfTwo); 4] = [
        ("intersect", |a, b| only(a, |item| has(b, item))),
        ("difference", |a, b| only(a, |item| !has(b, item))),
        ("union", |a, b| only(&[a, b].concat(), |_| true)),
        ("symmetric_difference", |a, b| {
            only(&[a, b].concat(), |item| has(a, item) != has(b, item))
        }),
    ];
    for (name, combine) in sets {
        both(env, name, &["other"], move |value, given| {
            let other = given.need(name, "other")?;
            Ok(combine(&list(name, value)?, &list(name, &other)?).into())
        });
    }
    let combine = |mut given: Rest<Value>| {
        let named = given.last().filter(|last| last.is_kwargs()).cloned();
        if named.is_some() {
            given.pop();
        }
        let named = named.and_then(|named| named.get_attr("recursive").ok());
        let is_deep = named.is_some_and(|recursive| recursive.is_true());
        let mut all = Json::Object(serde_json::Map::new());
        if given.is_empty() {
            return Err(error("`combine` needs something"));
        }
        for block in given.iter() {
            if block.kind() != ValueKind::Map {
                return Err(error(format!("`combine` cannot use a {}", block.kind())));
            }
            merge(&mut all, to_json(block), is_deep);
        }
        Ok(Value::from_serialize(all))
    };
    env.add_function("combine", combine);
    env.add_filter("combine", combine);
    env.add_function("merge_response", |value: Value| merge_response(&value));

    register_filters(env);
    text::register(env);
    register_searches(env);
}

/// What stands behind a value only, or asks something about it.
fn register_filters(env: &mut Environment<'static>) {
    env.add_filter("contains", |value: Value, item: Value| is_in(&item, &value));
    env.add_test("contains", |value: Value, item: Value| is_in(&item, &value));
    env.add_filter("is_defined", |value: Value| {
        if value.is_undefined() {
            Err(error("something is not there"))
        } else {
            Ok(value)
        }
    });
    env.add_filter("ordinal", |value: Value| ordinal(&value));
    env.add_filter("ord", |value: Value| {
        let text = value.to_string();
        let mut letters = text.chars();
        match (letters.next(), letters.next()) {
            (Some(letter), None) => Ok(u32::from(letter)),
            _ => Err(error("`ord` needs one letter")),
        }
    });
    env.add_filter("from_json", |value: Value, given: Rest<Value>| {
        let given = Given::new(given, &["default"])?;
        let read = value
            .as_str()
            .and_then(|text| serde_json::from_str::<Json>(text).ok());
        read.map_or_else(
            || default_for("from_json", &value, &given),
            |read| Ok(Value::from_serialize(read)),
        )
    });
    env.add_filter("to_json", |value: Value, given: Rest<Value>| {
        let given = Given::new(given, &["ensure_ascii", "pretty_print", "sort_keys"])?;
        work::goes_through_all(&value)?;
        if has_nothing(&value) {
            return Err(error("`to_json` got something that is not there"));
        }
        let is_set = |name: &str| given.get(name).is_some_and(|value| value.is_true());
        written_json(&value, is_set("ensure_ascii"), is_set("pretty_print"))
    });
    env.add_filter("string", |value: Value| {
        work::goes_through_all(&value).map(|()| printed(&value))
    });
    env.add_filter("random", |value: Value| {
        let all = items(&value)?;
        let place = chance(all.len()).ok_or_else(|| error("`random` needs something"))?;
        Ok::<Value, Error>(all[place].clone())
    });
    both(env, "shuffle", &["seed"], |value, given| {
        let mut seed = given
            .get("seed")
            .filter(|seed| !seed.is_none())
            .map(|seed| {
                // The same seed gives the same order, though not that of Python.
                let sum =
                    |sum: u64, byte: u8| (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
                seed.to_string().bytes().fold(0xcbf2_9ce4_8422_2325, sum)
            });
        let mut left = items(value)?;
        let mut mixed = Vec::with_capacity(left.len());
        while !left.is_empty() {
            let count = left.len();
            let place = seed.as_mut().map_or_else(
                || chance(count),
                |seed| {
                    *seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                    let count = u64::try_from(count).unwrap_or(u64::MAX);
                    usize::try_from((*seed >> 32) % count).ok()
                },
            );
            mixed.push(left.swap_remove(place.unwrap_or(0)));
        }
        Ok(mixed.into())
    });

    env.add_test("list", |value: Value| value.kind() == ValueKind::Seq);
    env.add_test("string_like", |value: Value| value.as_str().is_some());
    env.add_test("datetime", |value: Value| {
        value.downcast_object_ref::<super::dates::Stamp>().is_some()
    });
}

/// `cv.boolean` of Home Assistant.
pub fn boolean(value: &Value) -> Option<bool> {
    if let Some(text) = value.as_str() {
        return match text.trim().to_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "enable" => Some(true),
            "0" | "false" | "no" | "off" | "disable" => Some(false),
            _ => None,
        };
    }
    Number::of(value).map(|number| number.real().abs() > 0.0 || number.real().is_nan())
}

fn has(list: &[Value], item: &Value) -> bool {
    list.iter().any(|known| is_equal(known, item))
}

/// Those of `list` that are `wanted`, each of them once.
fn only(list: &[Value], wanted: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for item in list {
        if wanted(item) && !has(&kept, item) {
            kept.push(item.clone());
        }
    }
    kept
}

/// The things in `value`, which is not a text.
fn list(name: &str, value: &Value) -> Result<Vec<Value>, Error> {
    if value.as_str().is_some() || !is_iterable(value) {
        return Err(error(format!(
            "`{name}` needs a list, not a {}",
            value.kind()
        )));
    }
    items(value)
}

fn flatten(
    value: &Value,
    levels: Option<i64>,
    depth: i64,
    flat: &mut Vec<Value>,
) -> Result<(), Error> {
    const DEEPEST: i64 = 50;
    if depth > DEEPEST {
        return Err(error("too many lists stand inside one another"));
    }
    for item in list("flatten", value)? {
        let is_list = item.as_str().is_none() && is_iterable(&item);
        if is_list && levels.is_none_or(|levels| depth < levels) {
            flatten(&item, levels, depth + 1, flat)?;
        } else {
            flat.push(item);
        }
    }
    Ok(())
}

fn merge(all: &mut Json, block: Json, is_deep: bool) {
    let (Json::Object(all), Json::Object(block)) = (all, block) else {
        return;
    };
    for (name, value) in block {
        match all.get_mut(&name) {
            Some(known) if is_deep && known.is_object() && value.is_object() => {
                merge(known, value, true);
            }
            _ => {
                all.insert(name, value);
            }
        }
    }
}

/// The answers of several entities in one list.
fn merge_response(value: &Value) -> Answer {
    let wrong = || error("`merge_response` needs the answer of an action");
    if value.kind() != ValueKind::Map {
        return Err(wrong());
    }
    let mut all = Vec::new();
    // In the order in which they stand there.
    for key in value.try_iter()? {
        let Json::Object(mut answer) = to_json(&value.get_item(&key)?) else {
            return Err(wrong());
        };
        let (entity_id, mut is_list) = (key.to_string(), false);
        let mut only = answer.iter().next();
        if let Some((name, Json::Array(items))) = only.take_if(|_| answer.len() == 1) {
            is_list = true;
            for item in items {
                let mut item = item.clone();
                if let Json::Object(fields) = &mut item {
                    if fields.contains_key("entity_id") {
                        return Err(error("the answer has an `entity_id` already"));
                    }
                    fields.insert("entity_id".into(), entity_id.clone().into());
                    fields.insert("value_key".into(), name.clone().into());
                }
                all.push(item);
            }
        }
        if !is_list {
            if answer.contains_key("entity_id") {
                return Err(error("the answer has an `entity_id` already"));
            }
            answer.insert("entity_id".into(), entity_id.into());
            all.push(Json::Object(answer));
        }
    }
    Ok(Value::from_serialize(all))
}

/// Whether something in `value` is not defined.
fn has_nothing(value: &Value) -> bool {
    let is_block = value.kind() == ValueKind::Map;
    value.is_undefined()
        || matches!(value.kind(), ValueKind::Seq | ValueKind::Map)
            && value.try_iter().is_ok_and(|mut all| {
                all.any(|item| {
                    let item = if is_block {
                        value.get_item(&item)
                    } else {
                        Ok(item)
                    };
                    item.is_ok_and(|item| has_nothing(&item))
                })
            })
}

fn written_json(value: &Value, is_ascii: bool, is_pretty: bool) -> Result<String, Error> {
    let value = to_json(value);
    if !is_ascii {
        let written = if is_pretty {
            serde_json::to_string_pretty(&value)
        } else {
            serde_json::to_string(&value)
        };
        return written.map_err(|reason| error(reason.to_string()));
    }
    let mut written = String::new();
    write_ascii(&value, is_pretty.then_some(0), &mut written);
    Ok(written)
}

/// `value` as `json.dumps` of Python writes it, without letters beyond ASCII.
fn write_ascii(value: &Json, depth: Option<usize>, text: &mut String) {
    let line = |depth: Option<usize>, text: &mut String| {
        if let Some(depth) = depth {
            let _ = write!(text, "\n{}", "  ".repeat(depth));
        }
    };
    let deeper = depth.map(|depth| depth + 1);
    let comma = if depth.is_some() { "," } else { ", " };
    let quoted = |inside: &str, text: &mut String| {
        for c in serde_json::to_string(inside).unwrap_or_default().chars() {
            if c.is_ascii() {
                text.push(c);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(text, "\\u{unit:04x}");
                }
            }
        }
    };
    match value {
        Json::String(inside) => quoted(inside, text),
        Json::Array(items) if !items.is_empty() => {
            text.push('[');
            for (index, item) in items.iter().enumerate() {
                text.push_str(if index > 0 { comma } else { "" });
                line(deeper, text);
                write_ascii(item, deeper, text);
            }
            line(depth, text);
            text.push(']');
        }
        Json::Object(fields) if !fields.is_empty() => {
            text.push('{');
            for (index, (name, item)) in fields.iter().enumerate() {
                text.push_str(if index > 0 { comma } else { "" });
                line(deeper, text);
                quoted(name, text);
                text.push_str(": ");
                write_ascii(item, deeper, text);
            }
            line(depth, text);
            text.push('}');
        }
        other => text.push_str(&other.to_string()),
    }
}

/// One of `count` places by chance, `None` if there is none.
fn chance(count: usize) -> Option<usize> {
    let count = u128::try_from(count).ok()?;
    let place = ulid::Ulid::generate().random().checked_rem(count)?;
    usize::try_from(place).ok()
}

fn search_for(pattern: &str, ignores_case: bool) -> Result<Regex, Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(ignores_case)
        .backtrack_limit(LONGEST_SEARCH)
        .max_prog_size(LARGEST_PATTERN)
        // What a group has found, once more: Python compares the small letters.
        .backref_fold(Some(|sign| sign.to_lowercase().next().unwrap_or(sign)))
        .build()
        // The pattern can be what an entity says, and the reason repeats it.
        .map_err(|_| error("this pattern cannot be searched for"))
}

fn given_up(reason: &fancy_regex::Error) -> Error {
    error(format!("the search was given up: {reason}"))
}

/// Everything that is found of `regex`: the text, or that of its group, or
/// those of its groups.
fn findall(value: &Value, given: &Given) -> Result<Vec<Value>, Error> {
    let regex = pattern(given)?;
    let found = |part: Captures<'_, str>| {
        let group = |place: usize| {
            part.get(place)
                .map_or("", |group| group.as_str())
                .to_owned()
        };
        match part.len() {
            1 => Value::from(group(0)),
            2 => Value::from(group(1)),
            count => Value::from((1..count).map(group).collect::<Vec<_>>()),
        }
    };
    let text = value.to_string();
    let all = regex.captures_iter(text.as_str());
    all.map(|part| part.map(found).map_err(|reason| given_up(&reason)))
        .collect()
}

fn pattern(given: &Given) -> Result<Regex, Error> {
    let find = given.get("find").map(|find| find.to_string());
    let ignores_case = given.get("ignorecase").is_some_and(|yes| yes.is_true());
    search_for(&find.unwrap_or_default(), ignores_case)
}

fn register_searches(env: &mut Environment<'static>) {
    let matches = |value: Value, given: Rest<Value>| {
        let given = Given::new(given, &["find", "ignorecase"])?;
        let text = value.to_string();
        let regex = pattern(&given)?;
        let found = regex.find(&text).map_err(|reason| given_up(&reason))?;
        if found.is_some_and(|found| found.start() == 0) {
            return Ok::<bool, Error>(true);
        }
        // Only the first one was looked at, and `match` is about the start.
        let find = given
            .get("find")
            .map(|find| find.to_string())
            .unwrap_or_default();
        let ignores_case = given.get("ignorecase").is_some_and(|yes| yes.is_true());
        let at_start = search_for(&format!(r"\A(?:{find})"), ignores_case)?;
        at_start.is_match(&text).map_err(|reason| given_up(&reason))
    };
    env.add_filter("regex_match", matches);
    env.add_test("match", matches);
    let searches = |value: Value, given: Rest<Value>| {
        let given = Given::new(given, &["find", "ignorecase"])?;
        pattern(&given)?
            .is_match(&value.to_string())
            .map_err(|reason| given_up(&reason))
    };
    env.add_filter("regex_search", searches);
    env.add_test("search", searches);
    env.add_filter("regex_replace", |value: Value, given: Rest<Value>| {
        let given = Given::new(given, &["find", "replace", "ignorecase"])?;
        let regex = pattern(&given)?;
        let with = given
            .get("replace")
            .map(|with| with.to_string())
            .unwrap_or_default();
        let text = value.to_string();
        let (mut replaced, mut copied) = (String::new(), 0);
        for part in regex.captures_iter(text.as_str()) {
            let part = part.map_err(|reason| given_up(&reason))?;
            let Some(whole) = part.get(0) else { continue };
            replaced.push_str(&text[copied..whole.start()]);
            replaced.push_str(&filled_in(&with, &part)?);
            copied = whole.end();
        }
        replaced.push_str(&text[copied..]);
        Ok::<String, Error>(replaced)
    });
    env.add_filter("regex_findall", |value: Value, given: Rest<Value>| {
        findall(&value, &Given::new(given, &["find", "ignorecase"])?)
    });
    env.add_filter("regex_findall_index", |value: Value, given: Rest<Value>| {
        let given = Given::new(given, &["find", "index", "ignorecase"])?;
        let all = findall(&value, &given)?;
        let index = given.get("index").as_ref().and_then(place).unwrap_or(0);
        let from_end = i64::try_from(all.len()).unwrap_or(i64::MAX) + index;
        let index = usize::try_from(if index < 0 { from_end } else { index }).ok();
        let found = index.and_then(|index| all.get(index));
        found
            .cloned()
            .ok_or_else(|| error("there is no such match"))
    });
}

/// `with` as Python fills it in: `\1` and `\g<name>` are the groups.
fn filled_in(with: &str, part: &Captures<'_, str>) -> Result<String, Error> {
    let no_group = || error("there is no such group in what is put in its place");
    let mut text = String::new();
    let mut signs = with.chars().peekable();
    while let Some(sign) = signs.next() {
        if sign != '\\' {
            text.push(sign);
            continue;
        }
        match signs.next() {
            Some(first) if first.is_ascii_digit() => {
                let mut number = first.to_digit(10).unwrap_or(0);
                if let Some(second) = signs.next_if(char::is_ascii_digit) {
                    number = number * 10 + second.to_digit(10).unwrap_or(0);
                }
                let number = usize::try_from(number).unwrap_or(0);
                if number >= part.len() {
                    return Err(no_group());
                }
                text.push_str(part.get(number).map_or("", |group| group.as_str()));
            }
            Some('g') if signs.next_if_eq(&'<').is_some() => {
                let name: String = signs.by_ref().take_while(|c| *c != '>').collect();
                let group = match name.parse::<usize>() {
                    Ok(number) if number < part.len() => part.get(number),
                    Ok(_) => return Err(no_group()),
                    Err(_) => part.name(&name),
                };
                text.push_str(group.map_or("", |group| group.as_str()));
            }
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('\\') | None => text.push('\\'),
            Some(other) => {
                text.push('\\');
                text.push(other);
            }
        }
    }
    Ok(text)
}

/// Whether `value` can be calculated with.
pub fn is_number(value: &Value) -> bool {
    real(value).is_some_and(f64::is_finite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The most memory this program has had, in KB.
    fn peak() -> Result<u64, Box<dyn std::error::Error>> {
        let status = std::fs::read_to_string("/proc/self/status")?;
        let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
        let number = line.and_then(|line| line.split_whitespace().next());
        Ok(number.ok_or("no peak")?.parse()?)
    }

    /// Written out in full, these would have many millions of steps.
    #[test]
    fn a_pattern_has_100_000_steps_at_most() -> Result<(), Box<dyn std::error::Error>> {
        let (began, before) = (Instant::now(), peak()?);
        for pattern in [r"(?<a>x\g<a>?\g<a>?)", r"(?<a>x\g<a>?\g<a>?\g<a>?\g<a>?)"] {
            assert!(search_for(pattern, false).is_err(), "{pattern}");
        }
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(peak()? - before < 64 * 1024);
        // One that calls a group a few times is small.
        assert!(search_for(r"(?<a>[0-9]+)-\g<a>", false)?.is_match("on 12-24")?);
        Ok(())
    }

    /// What `re.search` of Python 3.13 gives with `re.IGNORECASE`.
    #[test]
    fn what_a_group_has_found_is_compared_as_python_does() -> Result<(), Box<dyn std::error::Error>>
    {
        for (text, is_found) in [
            ("aA", true),
            ("k\u{212a}", true),
            ("\u{df}\u{1e9e}", true),
            ("s\u{17f}", false),
            ("\u{3c3}\u{3c2}", false),
        ] {
            let found = search_for(r"(.)\1", true)?.is_match(text)?;
            assert_eq!(found, is_found, "{text}");
        }
        Ok(())
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Texts in a template: numbers written into them (`'%.1f' % 21.56`), what a
//! text, a list and a block can do (`name.split(' ')`), and the filters for
//! texts that the engine does not have.

use minijinja::value::{Kwargs, Rest, Value, ValueKind};
use minijinja::{Environment, Error, ErrorKind};

use super::numbers::place;
use super::python::{Number, error, is_equal, items, real};
use super::value::printed;

/// The longest text a format or a filter fills up to.
const LONGEST: usize = 10_000;

pub fn register(env: &mut Environment<'static>) {
    env.add_filter("format", |format: &str, given: Rest<Value>| {
        percent(format, given.0)
    });
    env.add_filter("center", |value: Value, width: Option<usize>| {
        let width = width.unwrap_or(80).min(LONGEST);
        pad(&value.to_string(), width, ' ', '^')
    });
    env.add_filter("wordcount", |value: Value| {
        let text = value.to_string();
        let words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
        words.filter(|word| !word.is_empty()).count()
    });
    env.add_filter("truncate", |value: Value, given: Rest<Value>| {
        let names = &["length", "killwords", "end", "leeway"];
        let given = super::python::Given::new(given, names)?;
        let number = |name: &str, other: usize| {
            let given = given.get(name).as_ref().and_then(place);
            given.and_then(|n| usize::try_from(n).ok()).unwrap_or(other)
        };
        let (length, leeway) = (number("length", 255), number("leeway", 5));
        let end = given
            .get("end")
            .map_or_else(|| "...".to_owned(), |end| end.to_string());
        let text = value.to_string();
        if text.chars().count() <= length + leeway {
            return Ok::<String, Error>(text);
        }
        let room = length.checked_sub(end.chars().count());
        let room = room.ok_or_else(|| error("there is no room for a text in `truncate`"))?;
        let cut: String = text.chars().take(room).collect();
        let kills = given.get("killwords").is_some_and(|kills| kills.is_true());
        let cut = match cut.rsplit_once(' ') {
            Some((words, _)) if !kills => words.to_owned(),
            _ => cut,
        };
        Ok(cut + &end)
    });
}

/// `text` with `fill` around it, up to `width` letters.
fn pad(text: &str, width: usize, fill: char, side: char) -> String {
    let missing = width.min(LONGEST).saturating_sub(text.chars().count());
    let left = match side {
        '<' => 0,
        '^' => missing / 2,
        _ => missing,
    };
    let fill = |count: usize| String::from(fill).repeat(count);
    format!("{}{text}{}", fill(left), fill(missing - left))
}

/// How a number or a text is written.
#[derive(Debug, Default, Clone)]
struct Form {
    fill: Option<char>,
    side: Option<char>,
    sign: Option<char>,
    has_prefix: bool,
    has_zeros: bool,
    width: usize,
    groups: Option<char>,
    places: Option<usize>,
    kind: Option<char>,
}

impl Form {
    fn write(&self, value: &Value) -> Result<String, Error> {
        let wrong = || {
            let kind = self.kind.map(String::from).unwrap_or_default();
            error(format!("a {} cannot be written as `{kind}`", value.kind()))
        };
        let number = Number::of(value);
        let whole = || match number {
            Some(Number::Whole(whole)) => Ok(whole),
            Some(Number::Real(real)) => super::python::whole_part(real).ok_or_else(wrong),
            None => Err(wrong()),
        };
        let places = self.places.unwrap_or(6).min(100);
        let digits = match self.kind {
            Some('d' | 'i' | 'u') => whole()?.unsigned_abs().to_string(),
            Some('x') => format!("{:x}", whole()?.unsigned_abs()),
            Some('X') => format!("{:X}", whole()?.unsigned_abs()),
            Some('o') => format!("{:o}", whole()?.unsigned_abs()),
            Some('b') => format!("{:b}", whole()?.unsigned_abs()),
            Some('f' | 'F') => format!("{:.places$}", number.ok_or_else(wrong)?.real().abs()),
            Some('%') => {
                let part = number.ok_or_else(wrong)?.real().abs() * 100.0;
                format!("{part:.places$}%")
            }
            Some('e' | 'E') => {
                let written = format!("{:.places$e}", number.ok_or_else(wrong)?.real().abs());
                let (digits, power) = written.split_once('e').unwrap_or((&written, "0"));
                let (sign, power) = power
                    .strip_prefix('-')
                    .map_or(('+', power), |power| ('-', power));
                let written = format!("{digits}e{sign}{power:0>2}");
                if self.kind == Some('E') {
                    written.to_uppercase()
                } else {
                    written
                }
            }
            Some('g') => shortest(number.ok_or_else(wrong)?.real().abs(), places.max(1)),
            Some('s' | 'r') | None if number.is_none() || self.kind == Some('s') => {
                let text = printed(value);
                let text = match self.places {
                    Some(places) => text.chars().take(places).collect(),
                    None => text,
                };
                let side = self.side.unwrap_or('<');
                return Ok(pad(&text, self.width, self.fill.unwrap_or(' '), side));
            }
            None if self.places.is_some() => {
                shortest(number.ok_or_else(wrong)?.real().abs(), places.max(1))
            }
            None => printed(value).trim_start_matches('-').to_owned(),
            Some(_) => return Err(wrong()),
        };
        let is_negative = match number {
            Some(Number::Whole(whole)) => whole < 0,
            Some(Number::Real(real)) => real.is_sign_negative(),
            None => false,
        };
        let sign = match self.sign {
            _ if is_negative => "-",
            Some('+') => "+",
            Some(' ') => " ",
            _ => "",
        };
        let prefix = match self.kind {
            Some(kind @ ('x' | 'X' | 'o' | 'b')) if self.has_prefix => format!("0{kind}"),
            _ => String::new(),
        };
        let digits = match self.groups {
            Some(mark) => grouped(&digits, mark),
            None => digits,
        };
        let fill = self.fill.unwrap_or(if self.has_zeros { '0' } else { ' ' });
        if self.has_zeros && self.side.is_none() || self.side == Some('=') {
            let width = self.width.saturating_sub(sign.len() + prefix.len());
            return Ok(format!("{sign}{prefix}{}", pad(&digits, width, fill, '>')));
        }
        let text = format!("{sign}{prefix}{digits}");
        Ok(pad(&text, self.width, fill, self.side.unwrap_or('>')))
    }
}

/// `number` with so many digits that count, and no more than it needs.
fn shortest(number: f64, digits: usize) -> String {
    let written = format!("{number:.*e}", digits - 1);
    let (mantissa, power) = written.split_once('e').unwrap_or((&written, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let short = |text: &str| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text.to_owned()
        }
    };
    let places = i32::try_from(digits).unwrap_or(i32::MAX) - 1 - power;
    if power < -4 || places < 0 {
        let sign = if power < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", short(mantissa), power.abs());
    }
    short(&format!(
        "{number:.*}",
        usize::try_from(places).unwrap_or(0)
    ))
}

/// `1234567` as `1,234,567`.
fn grouped(digits: &str, mark: char) -> String {
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let (whole, rest) = digits.split_at(end);
    let mut text = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            text.push(mark);
        }
        text.push(digit);
    }
    text + rest
}

/// How many values `format` has a place for.
pub fn places(format: &str) -> usize {
    format.replace("%%", "").matches('%').count()
}

/// `format % given`: `'%.1f degrees' % 21.56`.
pub fn percent(format: &str, given: Vec<Value>) -> Result<String, Error> {
    let by_name = match given.as_slice() {
        [only] if only.kind() == ValueKind::Map => Some(only.clone()),
        _ => None,
    };
    let count = given.len();
    let mut given = given.into_iter();
    let mut taken = 0;
    let mut text = String::new();
    let mut signs = format.chars().peekable();
    while let Some(sign) = signs.next() {
        if sign != '%' {
            text.push(sign);
            continue;
        }
        if signs.next_if_eq(&'%').is_some() {
            text.push('%');
            continue;
        }
        let has_name = signs.next_if_eq(&'(').is_some();
        let name: Option<String> =
            has_name.then(|| signs.by_ref().take_while(|c| *c != ')').collect());
        let mut form = Form::default();
        while let Some(flag) = signs.next_if(|c| matches!(c, '-' | '+' | ' ' | '#' | '0')) {
            match flag {
                '-' => form.side = Some('<'),
                '0' => form.has_zeros = true,
                '#' => form.has_prefix = true,
                sign => form.sign = Some(sign),
            }
        }
        form.width = number(&mut signs).unwrap_or(0);
        if signs.next_if_eq(&'.').is_some() {
            form.places = Some(number(&mut signs).unwrap_or(0));
        }
        form.kind = signs.next();
        if form.kind.is_none() {
            return Err(error("a format ends in the middle"));
        }
        let value = match (&name, &by_name) {
            (Some(name), Some(values)) => values.get_attr(name)?,
            (Some(_), None) => return Err(error("a format needs names with values")),
            (None, _) => {
                taken += 1;
                let next = given.next();
                next.ok_or_else(|| error("there are not enough values for a format"))?
            }
        };
        text.push_str(&form.write(&value)?);
    }
    if by_name.is_none() && taken < count {
        return Err(error("there are too many values for a format"));
    }
    Ok(text)
}

fn number(signs: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<usize> {
    let mut digits = String::new();
    while let Some(digit) = signs.next_if(char::is_ascii_digit) {
        digits.push(digit);
    }
    digits.parse().ok()
}

/// `'{} and {name:.1f}'.format(…)`
fn formatted(format: &str, given: &[Value], by_name: Option<&Value>) -> Result<String, Error> {
    let mut text = String::new();
    let mut next = 0;
    let mut rest = format;
    while let Some(at) = rest.find(['{', '}']) {
        let (before, behind) = rest.split_at(at);
        text.push_str(before);
        if behind.starts_with("{{") || behind.starts_with("}}") {
            text.push_str(&behind[..1]);
            rest = &behind[2..];
            continue;
        }
        let field = behind
            .strip_prefix('{')
            .and_then(|inside| inside.split_once('}'));
        let (field, behind) = field.ok_or_else(|| error("a bracket of a format is missing"))?;
        let (name, form) = field.split_once(':').unwrap_or((field, ""));
        let (name, attributes) = name.split_once('.').unwrap_or((name, ""));
        let value = if name.is_empty() {
            next += 1;
            given.get(next - 1).cloned()
        } else if let Ok(place) = name.parse::<usize>() {
            given.get(place).cloned()
        } else {
            by_name.and_then(|values| values.get_attr(name).ok())
        };
        let value = value.filter(|value| !value.is_undefined());
        let mut value = value.ok_or_else(|| error(format!("there is no `{field}` to write")))?;
        for attribute in attributes.split('.').filter(|name| !name.is_empty()) {
            value = value.get_attr(attribute)?;
        }
        text.push_str(&form_of(form)?.write(&value)?);
        rest = behind;
    }
    Ok(text + rest)
}

/// The part of a field of a format behind the colon.
fn form_of(text: &str) -> Result<Form, Error> {
    let mut form = Form::default();
    let letters: Vec<char> = text.chars().collect();
    let is_side = |c: Option<&char>| matches!(c, Some('<' | '>' | '^' | '='));
    let mut from = 0;
    if is_side(letters.get(1)) {
        (form.fill, form.side) = (letters.first().copied(), letters.get(1).copied());
        from = 2;
    } else if is_side(letters.first()) {
        form.side = letters.first().copied();
        from = 1;
    }
    let rest: String = letters[from..].iter().collect();
    let mut signs = rest.chars().peekable();
    form.sign = signs.next_if(|c| matches!(c, '+' | '-' | ' '));
    form.has_prefix = signs.next_if_eq(&'#').is_some();
    form.has_zeros = signs.next_if_eq(&'0').is_some();
    form.width = number(&mut signs).unwrap_or(0);
    form.groups = signs.next_if(|c| matches!(c, ',' | '_'));
    if signs.next_if_eq(&'.').is_some() {
        form.places = Some(number(&mut signs).unwrap_or(0));
    }
    form.kind = signs.next();
    if signs.next().is_some() {
        return Err(error(format!("`{text}` is no way to write a value")));
    }
    Ok(form)
}

/// The methods that values have here, for a look at a template.
pub const METHODS: &[&str] = &[
    // Of a text.
    "capitalize",
    "count",
    "endswith",
    "find",
    "format",
    "isalpha",
    "isdecimal",
    "isdigit",
    "isnumeric",
    "join",
    "ljust",
    "lower",
    "lstrip",
    "partition",
    "removeprefix",
    "removesuffix",
    "replace",
    "rfind",
    "rjust",
    "rpartition",
    "rsplit",
    "rstrip",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "title",
    "upper",
    "zfill",
    // Of a list and of a block.
    "copy",
    "get",
    "index",
    "items",
    "keys",
    "values",
    // Of times.
    "astimezone",
    "date",
    "isocalendar",
    "isoformat",
    "isoweekday",
    "strftime",
    "time",
    "timestamp",
    "total_seconds",
    "toordinal",
    "utcoffset",
    "weekday",
];

/// What the methods of Python give that the engine does not have.
pub fn method(value: &Value, name: &str, args: &[Value]) -> Result<Value, Error> {
    let (args, by_name) = match args.split_last() {
        Some((last, rest)) if last.is_kwargs() => (rest, Some(last)),
        _ => (args, None),
    };
    if let Some(text) = value.as_str() {
        return of_text(text, name, args, by_name);
    }
    match value.kind() {
        ValueKind::Map => of_block(value, name, args),
        ValueKind::Seq => {
            let wanted = args.first().cloned().unwrap_or_default();
            let list = items(value)?;
            match name {
                "count" => {
                    let same = list.iter().filter(|item| is_equal(item, &wanted));
                    Ok(Value::from(same.count()))
                }
                "index" => {
                    let place = list.iter().position(|item| is_equal(item, &wanted));
                    let place = place.ok_or_else(|| error("it is not in the list"))?;
                    Ok(Value::from(place))
                }
                "copy" => Ok(value.clone()),
                _ => Err(ErrorKind::UnknownMethod.into()),
            }
        }
        _ => Err(ErrorKind::UnknownMethod.into()),
    }
}

fn of_block(block: &Value, name: &str, args: &[Value]) -> Result<Value, Error> {
    let pair = |key: Value| {
        let value = block.get_item(&key).unwrap_or_default();
        Value::from(vec![key, value])
    };
    Ok(match name {
        "items" => block.try_iter()?.map(pair).collect(),
        "keys" => block.try_iter()?.collect(),
        "values" => block
            .try_iter()?
            .map(|key| block.get_item(&key).unwrap_or_default())
            .collect(),
        "copy" => block.clone(),
        "get" => {
            let key = args.first().ok_or_else(|| error("`get` needs a name"))?;
            let found = block
                .get_item(key)
                .ok()
                .filter(|found| !found.is_undefined());
            found.unwrap_or_else(|| args.get(1).cloned().unwrap_or_else(|| Value::from(())))
        }
        _ => return Err(ErrorKind::UnknownMethod.into()),
    })
}

/// The texts of `list` with `text` between them.
fn joined(text: &str, list: Option<&Value>) -> Result<String, Error> {
    let list = list.ok_or_else(|| error("`join` needs a list"))?;
    let mut parts = Vec::new();
    for item in items(list)? {
        let part = item.as_str().ok_or_else(|| error("`join` needs texts"))?;
        parts.push(part.to_owned());
    }
    Ok(parts.join(text))
}

/// `text` with a large letter at its beginning and small ones behind it.
fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().collect::<String>());
    first.unwrap_or_default() + &letters.as_str().to_lowercase()
}

fn of_text(
    text: &str,
    name: &str,
    args: &[Value],
    by_name: Option<&Value>,
) -> Result<Value, Error> {
    let named = |name: &str| {
        let by_name = by_name.and_then(|by_name| Kwargs::try_from(by_name.clone()).ok())?;
        by_name.get::<Value>(name).ok()
    };
    let argument = |index: usize| args.get(index).and_then(Value::as_str);
    let first = || argument(0).ok_or_else(|| error(format!("`{name}` needs a text")));
    // One text or several in a list, as `startswith` takes them.
    let any = |fits: &dyn Fn(&str) -> bool| match args.first() {
        Some(list) if list.kind() == ValueKind::Seq => {
            Ok(items(list)?.iter().filter_map(Value::as_str).any(fits))
        }
        _ => first().map(fits),
    };
    let letters = || argument(0).map(|letters| letters.chars().collect::<Vec<char>>());
    let is_cut = |c: char| letters().map_or_else(|| c.is_whitespace(), |cut| cut.contains(&c));
    let is_all = |belongs: fn(char) -> bool| !text.is_empty() && text.chars().all(belongs);
    let at = |place: Option<usize>| {
        let letters = place.map(|place| text[..place].chars().count());
        letters.and_then(|n| i64::try_from(n).ok()).unwrap_or(-1)
    };
    let three = |parts: [&str; 3]| Value::from(parts.map(str::to_owned).to_vec());
    let width = || {
        let width = args
            .first()
            .and_then(real)
            .and_then(super::python::whole_part);
        let width = width.and_then(|width| usize::try_from(width).ok());
        width.ok_or_else(|| error(format!("`{name}` needs a width")))
    };
    Ok(match name {
        "lower" => text.to_lowercase().into(),
        "upper" => text.to_uppercase().into(),
        "title" => title(text).into(),
        "capitalize" => capitalized(text).into(),
        "strip" => text.trim_matches(is_cut).into(),
        "lstrip" => text.trim_start_matches(is_cut).into(),
        "rstrip" => text.trim_end_matches(is_cut).into(),
        "startswith" => any(&|start| text.starts_with(start))?.into(),
        "endswith" => any(&|end| text.ends_with(end))?.into(),
        "removeprefix" => text.strip_prefix(first()?).unwrap_or(text).into(),
        "removesuffix" => text.strip_suffix(first()?).unwrap_or(text).into(),
        "replace" => {
            let (old, new) = (first()?, argument(1));
            let new = new.ok_or_else(|| error("`replace` needs two texts"))?;
            let count = args.get(2).and_then(place);
            let count = count.and_then(|n| usize::try_from(n).ok());
            count
                .map_or_else(
                    || text.replace(old, new),
                    |count| text.replacen(old, new, count),
                )
                .into()
        }
        "split" | "rsplit" => {
            let most = args.get(1).cloned().or_else(|| named("maxsplit"));
            let most = most.as_ref().and_then(place);
            let most = most
                .and_then(|most| usize::try_from(most).ok())
                .unwrap_or(LONGEST);
            split(text, argument(0), most, name == "rsplit")?
        }
        "splitlines" => text.lines().map(Value::from).collect(),
        "partition" => match text.split_once(first()?) {
            Some((before, behind)) => three([before, first()?, behind]),
            None => three([text, "", ""]),
        },
        "rpartition" => match text.rsplit_once(first()?) {
            Some((before, behind)) => three([before, first()?, behind]),
            None => three(["", "", text]),
        },
        "join" => joined(text, args.first())?.into(),
        "find" => at(text.find(first()?)).into(),
        "rfind" => at(text.rfind(first()?)).into(),
        "index" => {
            let place = at(text.find(first()?));
            if place < 0 {
                return Err(error("it is not in the text"));
            }
            place.into()
        }
        "count" => text.matches(first()?).count().into(),
        "isdigit" | "isnumeric" | "isdecimal" => is_all(char::is_numeric).into(),
        "isalpha" => is_all(char::is_alphabetic).into(),
        "zfill" => {
            let digits = text.strip_prefix(['-', '+']);
            let (sign, digits) = digits.map_or(("", text), |digits| (&text[..1], digits));
            let width = width()?.saturating_sub(sign.len());
            format!("{sign}{}", pad(digits, width, '0', '>')).into()
        }
        "ljust" | "rjust" => {
            let fill = argument(1)
                .and_then(|fill| fill.chars().next())
                .unwrap_or(' ');
            let side = if name == "ljust" { '<' } else { '>' };
            pad(text, width()?, fill, side).into()
        }
        "format" => formatted(text, args, by_name)?.into(),
        _ => return Err(ErrorKind::UnknownMethod.into()),
    })
}

/// Every word with a capital letter in front.
fn title(text: &str) -> String {
    let mut is_inside = false;
    let mut written = String::new();
    for c in text.chars() {
        if is_inside {
            written.extend(c.to_lowercase());
        } else {
            written.extend(c.to_uppercase());
        }
        is_inside = c.is_alphabetic();
    }
    written
}

/// `text` cut at `mark`, or at its spaces, `most` times at most.
fn split(text: &str, mark: Option<&str>, most: usize, from_end: bool) -> Result<Value, Error> {
    let pieces: Vec<&str> = match mark {
        Some("") => return Err(error("`split` needs a text that is not empty")),
        Some(mark) if from_end => {
            let mut pieces: Vec<&str> = text.rsplitn(most + 1, mark).collect();
            pieces.reverse();
            pieces
        }
        Some(mark) => text.splitn(most + 1, mark).collect(),
        None => {
            let mut pieces = Vec::new();
            let mut rest = text.trim();
            while !rest.is_empty() {
                let next = if pieces.len() == most {
                    None
                } else if from_end {
                    rest.rsplit_once(char::is_whitespace)
                        .map(|(a, b)| (b, a.trim_end()))
                } else {
                    rest.split_once(char::is_whitespace)
                        .map(|(a, b)| (a, b.trim_start()))
                };
                let (piece, behind) = next.unwrap_or((rest, ""));
                pieces.push(piece);
                rest = behind;
            }
            if from_end {
                pieces.reverse();
            }
            pieces
        }
    };
    Ok(pieces.into_iter().map(Value::from).collect())
}

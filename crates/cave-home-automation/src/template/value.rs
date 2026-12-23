// SPDX-License-Identifier: Apache-2.0
//! What a template gives: a text, or the value that is written in it.
//!
//! Everything a template prints is a text. Home Assistant looks at it once
//! more, and where a value of Python stands there it takes that: `{{ 5 }}` is
//! a number, `{{ [1, 2] }}` a list and `{{ '007' }}` a text.
//!
//! # Upstream: `homeassistant/helpers/template/__init__.py::_cached_parse_result`

use std::fmt::Write as _;

use minijinja::value::{Value, ValueKind};
use serde_json::{Map, Number, Value as Json};

/// Whether `text` has a template in it (`is_template_string`).
pub fn is_template(text: &str) -> bool {
    text.contains("{{") || text.contains("{%") || text.contains("{#")
}

/// What `value` is, for a message about it. The value itself is not for a log:
/// it can be what an entity says, and so where somebody is.
pub fn kind(value: &Json) -> ValueKind {
    Value::from_serialize(value).kind()
}

/// `value` as JSON has it. What JSON does not have is the text it prints.
pub fn to_json(value: &Value) -> Json {
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => Json::Null,
        ValueKind::Bool => Json::Bool(value.is_true()),
        ValueKind::Number => serde_json::to_value(value).unwrap_or(Json::Null),
        ValueKind::Seq | ValueKind::Iterable => value
            .try_iter()
            .map(|items| items.map(|item| to_json(&item)).collect())
            .unwrap_or_default(),
        ValueKind::Map => {
            let pairs = value.try_iter().into_iter().flatten().map(|key| {
                let item = value.get_item(&key).unwrap_or_default();
                (key.to_string(), to_json(&item))
            });
            Json::Object(pairs.collect::<Map<_, _>>())
        }
        _ => Json::String(value.to_string()),
    }
}

/// `value` as Python writes it into a text.
pub fn printed(value: &Value) -> String {
    if value.is_undefined() {
        return String::new();
    }
    match value.kind() {
        ValueKind::Seq | ValueKind::Iterable | ValueKind::Map => {
            let mut text = String::new();
            write_repr(value, &mut text);
            text
        }
        _ => value.to_string(),
    }
}

/// `value` as it stands inside a list that Python prints.
fn write_repr(value: &Value, text: &mut String) {
    match value.kind() {
        ValueKind::Undefined => text.push_str("Undefined"),
        ValueKind::String => write_quoted(value.as_str().unwrap_or_default(), text),
        ValueKind::Seq | ValueKind::Iterable => {
            text.push('[');
            for (index, item) in value.try_iter().into_iter().flatten().enumerate() {
                if index > 0 {
                    text.push_str(", ");
                }
                write_repr(&item, text);
            }
            text.push(']');
        }
        ValueKind::Map => {
            text.push('{');
            for (index, key) in value.try_iter().into_iter().flatten().enumerate() {
                if index > 0 {
                    text.push_str(", ");
                }
                write_repr(&key, text);
                text.push_str(": ");
                write_repr(&value.get_item(&key).unwrap_or_default(), text);
            }
            text.push('}');
        }
        _ => {
            let _ = write!(text, "{value}");
        }
    }
}

/// `inside` in the quotes Python takes for it.
fn write_quoted(inside: &str, text: &mut String) {
    let quote = if inside.contains('\'') && !inside.contains('"') {
        '"'
    } else {
        '\''
    };
    text.push(quote);
    for c in inside.chars() {
        match c {
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            c if c == quote => {
                text.push('\\');
                text.push(c);
            }
            c => text.push(c),
        }
    }
    text.push(quote);
}

/// The value that is written in `text`, or `text` as it is. A number counts
/// only if it is written the plain way ([`is_plain_number`]).
pub fn parsed(text: &str) -> Json {
    let as_it_is = || Json::String(text.to_owned());
    let mut reader = Literal {
        rest: text,
        depth: 0,
    };
    let Some(value) = reader.value().filter(|_| reader.rest.trim().is_empty()) else {
        return as_it_is();
    };
    match value {
        Json::String(_) => as_it_is(),
        Json::Number(_) if !is_plain_number(text) => as_it_is(),
        value => value,
    }
}

/// Whether `text` is a number in digits, with a sign and a point. `04` and
/// `1e3` are texts.
///
/// # Upstream: `homeassistant/helpers/template/__init__.py::_IS_NUMERIC`
pub fn is_plain_number(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let has_zero_in_front =
        digits.starts_with('0') && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
    !has_zero_in_front
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && digits.bytes().filter(|b| *b == b'.').count() < 2
}

/// Reads a value as Python writes it (`ast.literal_eval`).
struct Literal<'t> {
    rest: &'t str,
    depth: usize,
}

impl Literal<'_> {
    fn takes(&mut self, sign: char) -> bool {
        self.rest = self.rest.trim_start();
        let rest = self.rest.strip_prefix(sign);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn value(&mut self) -> Option<Json> {
        const DEEPEST: usize = 50;
        self.rest = self.rest.trim_start();
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        let value = match self.rest.chars().next()? {
            '[' => self.list('[', ']').map(|(items, _)| Json::Array(items)),
            // Something in brackets, or several things with commas.
            '(' => {
                let (mut items, has_comma) = self.list('(', ')')?;
                if items.len() == 1 && !has_comma {
                    items.pop()
                } else {
                    Some(Json::Array(items))
                }
            }
            '{' => self.pairs(),
            '\'' | '"' => self.texts(),
            _ => self.word(),
        };
        self.depth -= 1;
        value
    }

    /// The things between two brackets, and whether there is a comma.
    fn list(&mut self, open: char, close: char) -> Option<(Vec<Json>, bool)> {
        self.takes(open);
        let (mut items, mut has_comma) = (Vec::new(), false);
        while !self.takes(close) {
            if !items.is_empty() && !has_comma {
                return None;
            }
            items.push(self.value()?);
            has_comma = self.takes(',');
            if !has_comma {
                return self.takes(close).then_some((items, false));
            }
        }
        Some((items, has_comma))
    }

    /// Names with values. A set is a list here.
    fn pairs(&mut self) -> Option<Json> {
        self.takes('{');
        let (mut fields, mut items) = (Map::new(), Vec::new());
        loop {
            if self.takes('}') {
                break;
            }
            let key = self.value()?;
            if self.takes(':') {
                let name = match key {
                    Json::String(name) => name,
                    Json::Array(_) | Json::Object(_) => return None,
                    other => printed(&Value::from_serialize(other)),
                };
                fields.insert(name, self.value()?);
            } else if !items.contains(&key) {
                items.push(key);
            }
            if !self.takes(',') {
                if !self.takes('}') {
                    return None;
                }
                break;
            }
        }
        match (fields.is_empty(), items.is_empty()) {
            (_, true) => Some(Json::Object(fields)),
            (true, false) => Some(Json::Array(items)),
            (false, false) => None,
        }
    }

    /// One text in quotes, or several behind one another.
    fn texts(&mut self) -> Option<Json> {
        let mut text = String::new();
        while let Some(quote) = self.rest.trim_start().chars().next() {
            if !matches!(quote, '\'' | '"') {
                break;
            }
            self.takes(quote);
            let mut chars = self.rest.char_indices();
            loop {
                match chars.next()? {
                    (at, c) if c == quote => {
                        self.rest = &self.rest[at + 1..];
                        break;
                    }
                    (_, '\n') => return None,
                    (_, '\\') => match chars.next()?.1 {
                        'n' => text.push('\n'),
                        't' => text.push('\t'),
                        'r' => text.push('\r'),
                        c @ ('\\' | '\'' | '"') => text.push(c),
                        'x' => {
                            let digits: String = chars.by_ref().take(2).map(|(_, c)| c).collect();
                            text.push(char::from(u8::from_str_radix(&digits, 16).ok()?));
                        }
                        c @ ('u' | 'U') => {
                            let count = if c == 'u' { 4 } else { 8 };
                            let digits = chars.by_ref().take(count).map(|(_, c)| c);
                            let digits: String = digits.collect();
                            text.push(char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?);
                        }
                        c => {
                            text.push('\\');
                            text.push(c);
                        }
                    },
                    (_, c) => text.push(c),
                }
            }
        }
        Some(Json::String(text))
    }

    /// `True`, `False`, `None` or a number.
    fn word(&mut self) -> Option<Json> {
        let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '+' | '-');
        let end = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        match word {
            "True" => Some(Json::Bool(true)),
            "False" => Some(Json::Bool(false)),
            "None" => Some(Json::Null),
            _ => written_number(word).map(Json::Number),
        }
    }
}

/// The number that is written in `word`.
fn written_number(word: &str) -> Option<Number> {
    let digits = word.trim_start_matches(['+', '-']);
    if !digits.starts_with(|c: char| c.is_ascii_digit() || c == '.') || digits == "." {
        return None;
    }
    let is_negative = word[..word.len() - digits.len()].matches('-').count() % 2 == 1;
    let number = if is_negative {
        format!("-{digits}")
    } else {
        digits.to_owned()
    };
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        if digits.len() > 1 && digits.starts_with('0') && digits.bytes().any(|b| b != b'0') {
            return None;
        }
        let whole = number.parse::<i64>().ok().map(Number::from);
        return whole.or_else(|| number.parse::<u64>().ok().map(Number::from));
    }
    let is_real = digits
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    number
        .parse()
        .ok()
        .filter(|_| is_real)
        .and_then(Number::from_f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The answers are those of `Template._parse_result` in release 2026.5.2.
    #[test]
    fn a_text_with_a_value_in_it_is_the_value() {
        for (text, value) in [
            ("5", json!(5)),
            ("-5.50", json!(-5.5)),
            ("+5", json!(5)),
            ("5.", json!(5.0)),
            (".5", json!(0.5)),
            ("0", json!(0)),
            ("True", json!(true)),
            ("None", json!(null)),
            ("[1, 'a', (2, 3)]", json!([1, "a", [2, 3]])),
            ("[1, 2,]", json!([1, 2])),
            ("(1,)", json!([1])),
            ("(5)", json!("(5)")),
            ("{'a': 1, 'b': [True]}", json!({"a": 1, "b": [true]})),
            ("{}", json!({})),
            ("[]", json!([])),
            ("[1e3]", json!([1000.0])),
            ("[-1]", json!([-1])),
        ] {
            assert_eq!(parsed(text), value, "{text}");
        }
    }

    #[test]
    fn everything_else_stays_a_text() {
        for text in [
            "",
            "on",
            "true",
            "'5'",
            "007",
            "1e3",
            "1_000",
            "5 6",
            "[1 2]",
            "[a]",
            "{'a'}x",
            "[1",
            "nan",
            "inf",
            "0x10",
            "1.2.3",
            "-",
            ".",
            "10:30",
            "2026-01-14",
            "a: b",
            "[1]]",
            "()x",
            "{'a': 1, 2}",
            "5 %",
        ] {
            assert_eq!(parsed(text), json!(text), "{text}");
        }
    }

    #[test]
    fn lists_are_printed_as_python_prints_them() {
        for (value, text) in [
            (json!(["a", "it's", "\"'"]), r#"['a', "it's", '"\'']"#),
            (json!([1, 1.5, true, null]), "[1, 1.5, True, None]"),
            (json!({"a": {"b": ["c"]}}), "{'a': {'b': ['c']}}"),
            (json!("a"), "a"),
            (json!(null), "None"),
        ] {
            assert_eq!(printed(&Value::from_serialize(&value)), text);
        }
        assert_eq!(printed(&Value::UNDEFINED), "");
    }
}

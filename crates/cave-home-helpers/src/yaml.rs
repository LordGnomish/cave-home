// SPDX-License-Identifier: Apache-2.0
//! The text of a file as a tree of values that know their lines.
//!
//! A configuration has sections of others, with things in them this crate
//! knows nothing about. So what is wrong inside a value, a field that stands
//! there twice say, is kept in the tree and told by whoever reads that value.
//! Only a text that cannot be taken apart at all is a problem here.

use std::collections::HashMap;

use granit_parser::{ErrorKind, Event, Parser, ScalarStyle, Tag};
use serde_json::{Map, Number, json};

/// How many blocks can stand inside one another. The runner of rules takes as
/// many.
const MAX_DEPTH: usize = 64;

/// The most values in a tree, with what `*name` repeats written out.
const MAX_VALUES: usize = 200_000;

/// The longest text that is read.
const MAX_BYTES: usize = 1024 * 1024;

/// A value and the line it starts in, counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub line: usize,
    pub value: Value,
    /// How many values there are in it, itself included.
    size: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// `plain` is a text without quotes.
    Text {
        text: String,
        plain: bool,
    },
    /// Nothing behind the colon or the dash, or `null`, or `~`.
    Nothing,
    List(Vec<Node>),
    Fields(Vec<Field>),
    /// `!include scripts.yaml`: a word with an exclamation mark, and what
    /// follows it.
    Tagged {
        tag: String,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub line: usize,
    pub value: Node,
}

/// A text that cannot be read: the line, and why.
pub type Unreadable = (usize, &'static str);

/// Reads `text`. `None` if there is nothing in it.
pub fn read(text: &str) -> Result<Option<Node>, Unreadable> {
    if text.len() > MAX_BYTES {
        return Err((1, "the file is too long: it can have one megabyte"));
    }
    let mut builder = Builder::default();
    for event in Parser::new_from_str(text) {
        let (event, span) = event.map_err(|error| {
            let line = error.marker().line();
            let why = why(error.kind());
            // The error stands where the text before the tab began.
            let has_tab = |line: &str| line.trim_start_matches(' ').starts_with('\t');
            let tab = text.lines().skip(line.saturating_sub(1)).position(has_tab);
            let line = tab.filter(|_| why == TAB).map_or(line, |tab| line + tab);
            (line, why)
        })?;
        builder.event(event, span.start.line())?;
    }
    Ok(builder.root)
}

const TAB: &str = "there is a tab in front of the text; only spaces can stand there";

/// Why a text cannot be read, for a person.
const fn why(kind: &ErrorKind) -> &'static str {
    match kind {
        ErrorKind::TabNotAllowed
        | ErrorKind::TabInBlockIndentation
        | ErrorKind::TabInIndentation
        | ErrorKind::TabAtBlockScalarStart
        | ErrorKind::TabInPlainScalar => TAB,
        ErrorKind::UnclosedQuotedScalar | ErrorKind::DocumentIndicatorInQuotedScalar => {
            "a text in quotes begins here and has no quote at its end"
        }
        ErrorKind::UnclosedFlowCollection { .. }
        | ErrorKind::UnexpectedEofFlowSequence
        | ErrorKind::UnexpectedEofFlowMapping
        | ErrorKind::UnexpectedEofImplicitFlowMapping
        | ErrorKind::MismatchedFlowCollectionEnd { .. }
        | ErrorKind::MisplacedFlowCollectionEnd => "the brackets do not match",
        ErrorKind::SimpleKeyExpected | ErrorKind::InvalidSimpleKey => {
            "there is no colon behind this name"
        }
        ErrorKind::RecursionLimitExceeded => "too many blocks stand inside one another",
        ErrorKind::MappingValueNotAllowed | ErrorKind::InvalidColonPlacement => {
            "there is a colon too many, or this line is too far to the right; a text with a colon \
             in it needs quotes"
        }
        _ => "this cannot be read; look at the spaces in front of this line and the one above it",
    }
}

/// A list or a block of fields that is not complete.
struct Open {
    line: usize,
    mark: usize,
    size: usize,
    content: Content,
}

enum Content {
    List(Vec<Node>),
    Fields {
        done: Vec<Field>,
        name: Option<(String, usize)>,
    },
}

#[derive(Default)]
struct Builder {
    open: Vec<Open>,
    /// The values that carry a mark (`&name`).
    marked: HashMap<usize, Node>,
    root: Option<Node>,
    texts: usize,
    /// All values so far, also those that are kept for `*name`.
    size: usize,
}

impl Builder {
    fn event(&mut self, event: Event<'_>, line: usize) -> Result<(), Unreadable> {
        match event {
            Event::DocumentStart { .. } => {
                self.texts += 1;
                if self.texts > 1 {
                    return Err((line, "a second text begins here; a file can have one"));
                }
            }
            Event::Scalar {
                value,
                style,
                anchor_id,
                tag,
                ..
            } => {
                let plain = matches!(style, ScalarStyle::Plain { .. });
                let value = scalar(&value, plain, tag.as_deref());
                let node = Node {
                    line,
                    value,
                    size: 1,
                };
                return self.complete(node, anchor_id);
            }
            Event::SequenceStart { anchor_id, .. } => {
                return self.start(line, anchor_id, Content::List(Vec::new()));
            }
            Event::MappingStart { anchor_id, .. } => {
                let done = Vec::new();
                return self.start(line, anchor_id, Content::Fields { done, name: None });
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                if let Some(open) = self.open.pop() {
                    let value = match open.content {
                        Content::List(items) => Value::List(items),
                        Content::Fields { done, .. } => Value::Fields(merged(done)),
                    };
                    let (line, size) = (open.line, open.size);
                    return self.complete(Node { line, value, size }, open.mark);
                }
            }
            Event::Alias { anchor_id, .. } => {
                let Some(node) = self.marked.get(&anchor_id).cloned() else {
                    return Err((line, "a block cannot be repeated inside itself"));
                };
                return self.complete(node, 0);
            }
            _ => {}
        }
        Ok(())
    }

    fn start(&mut self, line: usize, mark: usize, content: Content) -> Result<(), Unreadable> {
        if self.open.len() == MAX_DEPTH {
            return Err((line, "too many blocks stand inside one another"));
        }
        self.open.push(Open {
            line,
            mark,
            size: 1,
            content,
        });
        Ok(())
    }

    /// Puts a complete value where it belongs: into the list or the block
    /// that is open, as its next item, name or value.
    fn complete(&mut self, node: Node, mark: usize) -> Result<(), Unreadable> {
        self.size += node.size;
        if self.size > MAX_VALUES {
            return Err((node.line, "there is too much in this file"));
        }
        if mark != 0 {
            self.marked.insert(mark, node.clone());
        }
        let Some(open) = self.open.last_mut() else {
            self.root = Some(node);
            return Ok(());
        };
        open.size += node.size;
        match &mut open.content {
            Content::List(items) => items.push(node),
            Content::Fields { done, name } => match name.take() {
                Some((name, line)) => done.push(Field {
                    name,
                    line,
                    value: node,
                }),
                None => match node.value {
                    Value::Text { text, .. } => *name = Some((text, node.line)),
                    _ => return Err((node.line, "a name with a colon behind it belongs here")),
                },
            },
        }
        Ok(())
    }
}

fn scalar(text: &str, plain: bool, tag: Option<&Tag>) -> Value {
    let text = text.to_owned();
    match tag.map(|tag| (tag, tag.core_suffix())) {
        Some((tag, None)) => Value::Tagged {
            tag: tag.original(),
            text,
        },
        Some((_, Some("str"))) => Value::Text { text, plain: false },
        _ if plain && matches!(text.as_str(), "" | "~" | "null" | "Null" | "NULL") => {
            Value::Nothing
        }
        _ => Value::Text { text, plain },
    }
}

/// `fields` with what `<<: *name` brings: every field of that block that does
/// not stand here itself. Of several blocks the first one counts.
fn merged(fields: Vec<Field>) -> Vec<Field> {
    let (merges, mut own): (Vec<Field>, Vec<Field>) =
        fields.into_iter().partition(|field| field.name == "<<");
    for merge in merges {
        let blocks = match merge.value.value {
            Value::List(blocks) => blocks,
            _ => vec![merge.value],
        };
        for block in blocks {
            let Value::Fields(fields) = block.value else {
                // Told as a field nobody knows.
                own.push(Field {
                    name: "<<".to_owned(),
                    line: merge.line,
                    value: block,
                });
                continue;
            };
            for field in fields {
                if own.iter().all(|there| there.name != field.name) {
                    own.push(field);
                }
            }
        }
    }
    own
}

impl Node {
    /// The value of the field `name`, if this is a block that has it.
    pub fn field(&self, name: &str) -> Option<&Self> {
        match &self.value {
            Value::Fields(fields) => fields
                .iter()
                .find(|field| field.name == name)
                .map(|field| &field.value),
            _ => None,
        }
    }

    /// The first word with an exclamation mark in it, and its line.
    pub fn tag(&self) -> Option<(usize, &str)> {
        match &self.value {
            Value::Tagged { tag, .. } => Some((self.line, tag)),
            Value::List(items) => items.iter().find_map(Self::tag),
            Value::Fields(fields) => fields.iter().find_map(|field| field.value.tag()),
            _ => None,
        }
    }

    /// The value as Home Assistant reads it: YAML 1.1, in which `on` without
    /// quotes is a yes and `0:30` a number.
    pub fn json(&self) -> serde_json::Value {
        match &self.value {
            Value::Nothing => serde_json::Value::Null,
            Value::Text { text, plain: true } => plain(text),
            Value::Text { text, .. } | Value::Tagged { text, .. } => json!(text),
            Value::List(items) => items.iter().map(Self::json).collect(),
            Value::Fields(fields) => {
                let mut map = Map::new();
                for field in fields {
                    map.insert(field.name.clone(), field.value.json());
                }
                serde_json::Value::Object(map)
            }
        }
    }
}

/// What a text without quotes means (`yaml/resolver.py` of `PyYAML` 6).
fn plain(text: &str) -> serde_json::Value {
    match text {
        "yes" | "Yes" | "YES" | "true" | "True" | "TRUE" | "on" | "On" | "ON" => {
            return json!(true);
        }
        "no" | "No" | "NO" | "false" | "False" | "FALSE" | "off" | "Off" | "OFF" => {
            return json!(false);
        }
        _ => {}
    }
    if let Some(whole) = whole(text) {
        return json!(whole);
    }
    real(text)
        .and_then(Number::from_f64)
        .map_or_else(|| json!(text), serde_json::Value::Number)
}

/// The whole number in `text`: also with `_` between the digits, `0x1F`,
/// `0b11`, `017` with eight as its base, and `1:30` with sixty.
fn whole(text: &str) -> Option<i64> {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let bare = digits.replace('_', "");
    let magnitude = if let Some(hex) = bare.strip_prefix("0x") {
        i64::from_str_radix(hex, 16).ok()?
    } else if let Some(bits) = bare.strip_prefix("0b") {
        i64::from_str_radix(bits, 2).ok()?
    } else if !digits.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    } else if bare.len() > 1 && bare.starts_with('0') {
        i64::from_str_radix(&bare, 8).ok()?
    } else if bare.contains(':') {
        by_sixty(&bare)?
    } else {
        bare.parse().ok()?
    };
    Some(sign * magnitude)
}

/// `1:30:00` as a number of seconds.
fn by_sixty(text: &str) -> Option<i64> {
    let mut parts = text.split(':');
    let mut value: i64 = parts.next()?.parse().ok()?;
    for part in parts {
        let digit: i64 = part.parse().ok().filter(|digit| (0..60).contains(digit))?;
        if part.len() > 2 {
            return None;
        }
        value = value.checked_mul(60)?.checked_add(digit)?;
    }
    Some(value)
}

/// The number with a point in `text`. `1e3` has none and is a text.
fn real(text: &str) -> Option<f64> {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (whole, rest) = digits.split_once('.')?;
    let is_part = |part: &str| part.bytes().all(|b| b.is_ascii_digit() || b == b'_');
    let (behind, power) = rest
        .split_once(['e', 'E'])
        .map_or((rest, None), |(behind, power)| (behind, Some(power)));
    let has_sign = power.is_none_or(|power| power.starts_with(['-', '+']));
    let has_digit = |part: &str| part.starts_with(|c: char| c.is_ascii_digit());
    let is_number = is_part(whole)
        && is_part(behind)
        && has_sign
        && (has_digit(whole) || (digits == text && whole.is_empty() && has_digit(behind)));
    is_number
        .then(|| text.replace('_', "").parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{Value, read};
    use serde_json::json;

    type TestResult = Result<(), String>;

    fn json(text: &str) -> Result<serde_json::Value, String> {
        let node = read(text).map_err(|(line, why)| format!("{line}: {why}"))?;
        Ok(node.map_or(serde_json::Value::Null, |node| node.json()))
    }

    /// Compared with `yaml.safe_load` of `PyYAML` 6.0.3 on 2026-12-23. A date is
    /// a value of its own there.
    #[test]
    fn a_text_without_quotes_means_what_it_means_there() -> TestResult {
        for (text, value) in [
            ("on", json!(true)),
            ("No", json!(false)),
            ("'on'", json!("on")),
            ("nO", json!("nO")),
            ("12", json!(12)),
            ("-1_000", json!(-1000)),
            ("0x1F", json!(31)),
            ("0b101", json!(5)),
            ("017", json!(15)),
            ("08", json!("08")),
            ("1:30", json!(90)),
            ("1:30:00", json!(5400)),
            ("1:60", json!("1:60")),
            ("00:05:00", json!("00:05:00")),
            ("1.5", json!(1.5)),
            ("1.", json!(1.0)),
            (".5", json!(0.5)),
            (".", json!(".")),
            ("-.5", json!("-.5")),
            ("0:30", json!("0:30")),
            ("1e3", json!("1e3")),
            ("1.0e3", json!("1.0e3")),
            ("1.0e+3", json!(1000.0)),
            ("2026-01-01", json!("2026-01-01")),
            ("~", json!(null)),
            ("", json!(null)),
            ("mdi:fan", json!("mdi:fan")),
            ("_1", json!("_1")),
        ] {
            assert_eq!(json(text)?, value, "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_block_can_be_repeated_and_added_to() -> TestResult {
        let text =
            "a: &a {min: 1, max: 2}\nb: *a\nc:\n  <<: *a\n  max: 3\nd:\n  <<: [{min: 7}, *a]";
        let read = json(text)?;
        assert_eq!(read["b"], json!({"min": 1, "max": 2}));
        assert_eq!(read["c"], json!({"min": 1, "max": 3}));
        assert_eq!(read["d"], json!({"min": 7, "max": 2}));
        Ok(())
    }

    #[test]
    fn a_value_knows_its_line() -> TestResult {
        let node = read("a:\n  - 1\n  - b: 2\n").map_err(|(_, why)| why)?;
        let list = node.as_ref().and_then(|node| node.field("a"));
        let Some(Value::List(items)) = list.map(|node| &node.value) else {
            return Err("no list".to_owned());
        };
        assert_eq!((items[0].line, items[1].line), (2, 3));
        assert_eq!(items[1].field("b").map(|node| node.line), Some(3));
        Ok(())
    }

    #[test]
    fn what_cannot_be_read_is_told_with_its_line() {
        for (text, line, part) in [
            ("a: 1\n\tb: 2", 2, "tab"),
            ("a: 'x", 1, "quote"),
            ("a: [1, 2", 1, "brackets"),
            ("a: b: c", 1, "colon"),
            ("a: 1\n---\nb: 2", 2, "second text"),
            ("a: &x [*x]", 1, "inside itself"),
        ] {
            let error = read(text).err();
            assert!(
                error.is_some_and(|(at, why)| at == line && why.contains(part)),
                "{text:?}: {error:?}"
            );
        }
        let deep = "[".repeat(100) + &"]".repeat(100);
        assert!(read(&deep).is_err());
        // Ten blocks, each with ten times the one before.
        let ten_times = |n: usize| {
            let before = vec![format!("*a{}", n - 1); 10].join(",");
            format!("a{n}: &a{n} [{before}]\n")
        };
        let wide: String = (1..10).map(ten_times).collect();
        let wide = "a0: &a0 [1,1,1,1,1,1,1,1,1,1]\n".to_owned() + &wide;
        assert!(read(&wide).is_err_and(|(_, why)| why.contains("too much")));
    }
}

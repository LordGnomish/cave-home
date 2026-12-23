// SPDX-License-Identifier: Apache-2.0
//! A part of a file as a text of its own.
//!
//! Some readers take a text, and answer with the lines of it. What stands in
//! several files, with secrets and blocks that are repeated, becomes one text
//! for them, and every line of it knows where it comes from.

use crate::node::{Node, Origin, Value};
use crate::problem::Place;
use std::fmt::Write as _;

/// Whether a text has the secrets in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secrets {
    /// For a reader in this program.
    Open,
    /// For a file: `!secret name` and `!env_var NAME` stand there again.
    Named,
}

/// A text, and where its lines come from.
pub struct Written {
    pub text: String,
    /// Where the whole of it stands.
    place: Place,
    /// That of each line.
    lines: Vec<Place>,
}

impl Written {
    /// Where the line comes from, counted from 1. One that is not there leads
    /// to the nearest one.
    #[must_use]
    pub fn place(&self, line: usize) -> &Place {
        let found = self.lines.get(line.saturating_sub(1));
        found.or_else(|| self.lines.last()).unwrap_or(&self.place)
    }
}

impl Node {
    /// This value and everything in it as a text, which reads the same.
    #[must_use]
    pub fn written(&self, secrets: Secrets) -> Written {
        let mut writer = Writer {
            secrets,
            text: String::new(),
            lines: Vec::new(),
        };
        match writer.in_line(self) {
            Some(text) => writer.line(&self.place, 0, &of_a_whole_text(text)),
            None => writer.block(self, 0),
        }
        Written {
            text: writer.text,
            place: self.place.clone(),
            lines: writer.lines,
        }
    }
}

struct Writer {
    secrets: Secrets,
    text: String,
    lines: Vec<Place>,
}

impl Writer {
    fn line(&mut self, place: &Place, indent: usize, text: &str) {
        // Writing to a text does not fail.
        let _ = writeln!(self.text, "{:indent$}{text}", "");
        self.lines.push(place.clone());
    }

    /// What stands in the line of the name or the dash. `None` is a block that
    /// needs lines of its own.
    fn in_line(&self, node: &Node) -> Option<String> {
        if self.secrets == Secrets::Named {
            match node.origin.as_deref() {
                Some(Origin::Secret(name)) => return Some(format!("!secret {}", name_of(name))),
                Some(Origin::Variable(words)) => {
                    return Some(format!("!env_var {}", name_of(words)));
                }
                None => {}
            }
        }
        match &node.value {
            Value::Nothing => Some(String::new()),
            Value::Text { text, plain: true } => Some(text.clone()),
            Value::Text { text, plain: false } => Some(in_quotes(text)),
            Value::List(items) if items.is_empty() => Some("[]".to_owned()),
            Value::Fields(fields) if fields.is_empty() => Some("{}".to_owned()),
            _ => None,
        }
    }

    /// A list or a block with something in it.
    fn block(&mut self, node: &Node, indent: usize) {
        match &node.value {
            Value::List(items) => {
                for item in items {
                    self.item(item, indent);
                }
            }
            Value::Fields(_) => self.fields(node, indent, ""),
            _ => {}
        }
    }

    fn item(&mut self, node: &Node, indent: usize) {
        match (self.in_line(node), &node.value) {
            (Some(text), _) => {
                let text = format!("- {text}");
                self.line(&node.place, indent, text.trim_end());
            }
            (None, Value::Fields(_)) => self.fields(node, indent, "- "),
            (None, _) => {
                self.line(&node.place, indent, "-");
                self.block(node, indent + 2);
            }
        }
    }

    /// The fields of a block, each in its line. `first` stands in front of the
    /// first one, and the others below the end of that.
    fn fields(&mut self, node: &Node, indent: usize, first: &str) {
        let Value::Fields(fields) = &node.value else {
            return;
        };
        let inner = indent + first.len();
        for (index, field) in fields.iter().enumerate() {
            let (at, before) = if index == 0 {
                (indent, first)
            } else {
                (inner, "")
            };
            let name = name_of(&field.name);
            if let Some(text) = self.in_line(&field.value) {
                let line = format!("{before}{name}: {text}");
                self.line(&field.place, at, line.trim_end());
            } else {
                self.line(&field.place, at, &format!("{before}{name}:"));
                self.block(&field.value, inner + 2);
            }
        }
    }
}

/// A name, in quotes unless every reader of YAML takes it for a text without
/// them, or for what it was.
fn name_of(name: &str) -> String {
    let is_plain = |c: char| c.is_alphanumeric() || "_-./ ".contains(c);
    let is_nothing = matches!(name, "~" | "null" | "Null" | "NULL");
    let begins = name.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    if begins && !is_nothing && !name.ends_with(' ') && name.chars().all(is_plain) {
        name.to_owned()
    } else {
        in_quotes(name)
    }
}

/// A text that is everything there is stands at the beginning of its line,
/// where three dashes or dots mean something else.
fn of_a_whole_text(text: String) -> String {
    if text.starts_with("---") || text.starts_with("...") {
        in_quotes(&text)
    } else {
        text
    }
}

/// `text` in quotation marks, in one line (YAML 1.2.2, 5.7 and 7.3.1).
fn in_quotes(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        // Writing to a text does not fail.
        let _ = match c {
            '"' => write!(quoted, "\\\""),
            '\\' => write!(quoted, "\\\\"),
            '\n' => write!(quoted, "\\n"),
            '\t' => write!(quoted, "\\t"),
            '\r' => write!(quoted, "\\r"),
            c if c.is_control() || (c.is_whitespace() && c != ' ') || c == '\u{feff}' => {
                write!(quoted, "\\U{:08X}", u32::from(c))
            }
            c => write!(quoted, "{c}"),
        };
    }
    quoted.push('"');
    quoted
}

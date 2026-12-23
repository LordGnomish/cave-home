// SPDX-License-Identifier: Apache-2.0
//! The settings in a block of a text, each of the kind it has to be.

use crate::problem::{Findings, cut, nearest};
use crate::value;
use crate::yaml::{Field, Node, Value};
use time::Duration;

/// A block of settings. What is wrong with one is told, and there is no value
/// then; whoever needs to know whether all of them could be used counts the
/// problems.
#[derive(Debug, Clone, Copy)]
pub struct Block<'n> {
    fields: &'n [Field],
    pub line: usize,
}

impl<'n> Block<'n> {
    /// The settings in `node`, all of them among `known`. `what` says whose
    /// they are, `a timer` say. Nothing at all is a block without settings.
    pub fn of(node: &'n Node, what: &str, known: &[&str], found: &mut Findings) -> Option<Self> {
        let block = Self {
            fields: match &node.value {
                Value::Fields(fields) => fields,
                Value::Nothing => &[],
                Value::Tagged { tag, .. } => {
                    found.tell(node.line, tagged(tag));
                    return None;
                }
                _ => {
                    let what = format!("the settings of {what} belong here, each with its name");
                    found.tell(node.line, what);
                    return None;
                }
            },
            line: node.line,
        };
        for (index, field) in block.fields.iter().enumerate() {
            let name = cut(&field.name);
            if let Some(first) = block.fields[..index].iter().find(|f| f.name == field.name) {
                let what = format!("`{name}` is here already, in line {}", first.line);
                found.tell(field.line, what);
            } else if !known.contains(&field.name.as_str()) {
                let hint = nearest(&field.name, known)
                    .map(|name| format!("; did you mean `{name}`?"))
                    .unwrap_or_default();
                let what = format!("`{name}` is not a setting of {what}{hint}");
                found.tell(field.line, what);
            }
        }
        Some(block)
    }

    /// The setting `name` with its line, if it is there.
    pub fn get(&self, name: &str) -> Option<(usize, &'n Node)> {
        let field = self.fields.iter().find(|field| field.name == name)?;
        // A block or a list begins in the line below its name.
        let line = match &field.value.value {
            Value::Nothing => field.line,
            _ => field.value.line,
        };
        Some((line, &field.value))
    }

    /// The setting `name`, which has to be there.
    pub fn needs(&self, name: &str, found: &mut Findings) {
        if self.get(name).is_none() {
            found.tell(self.line, format!("`{name}` is missing"));
        }
    }

    /// The setting `name` as `read` takes it, or that it has to be `kind`.
    pub fn read<T>(
        &self,
        name: &str,
        kind: &str,
        found: &mut Findings,
        read: impl FnOnce(&serde_json::Value) -> Option<T>,
    ) -> Option<T> {
        let (line, node) = self.get(name)?;
        if has_tag(node, found) {
            return None;
        }
        let value = read(&node.json());
        if value.is_none() {
            let what = match &node.value {
                Value::Nothing => format!("`{name}` has no value; it has to be {kind}"),
                Value::Text { text, .. } => {
                    format!("`{name}` has to be {kind}, and `{}` is not", cut(text))
                }
                _ => format!("`{name}` has to be {kind}"),
            };
            found.tell(line, what);
        }
        value
    }

    pub fn text(&self, name: &str, found: &mut Findings) -> Option<String> {
        let (line, node) = self.get(name)?;
        text(name, line, node, found)
    }

    pub fn yes_or_no(&self, name: &str, found: &mut Findings) -> Option<bool> {
        self.read(name, "yes or no", found, value::yes_or_no)
    }

    pub fn number(&self, name: &str, found: &mut Findings) -> Option<f64> {
        self.read(name, "a number", found, value::number)
    }

    /// A whole number from `least` to `most`.
    pub fn whole(
        &self,
        name: &str,
        (least, most): (i64, i64),
        found: &mut Findings,
    ) -> Option<i64> {
        let kind = match (least, most) {
            (i64::MIN, i64::MAX) => "a whole number".to_owned(),
            (_, i64::MAX) => format!("a whole number from {least} on"),
            _ => format!("a whole number from {least} to {most}"),
        };
        self.read(name, &kind, found, |value| {
            value::whole(value).filter(|number| (least..=most).contains(number))
        })
    }

    pub fn duration(&self, name: &str, found: &mut Findings) -> Option<Duration> {
        let (line, node) = self.get(name)?;
        // `5:00` is five minutes without quotes and five hours with them.
        if let Value::Text { text, plain: true } = &node.value {
            if text.matches(':').count() == 1 && node.json().is_number() {
                let what = format!(
                    "`{text}` can be read in two ways; write `0:{text}` for minutes and seconds, \
                     or `\"{text}\"` for hours and minutes"
                );
                found.tell(line, what);
                return None;
            }
        }
        let kind = "a length of time like `\"00:05:00\"` or a number of seconds";
        self.read(name, kind, found, value::duration)
    }

    /// `mdi:lamp`
    pub fn icon(&self, found: &mut Findings) -> Option<String> {
        let kind = "a picture like `mdi:lamp`";
        self.read("icon", kind, found, |value| {
            value::text(value).filter(|icon| icon.contains(':'))
        })
    }

    pub fn one_of(
        &self,
        name: &str,
        choices: &[&'static str],
        found: &mut Findings,
    ) -> Option<&'static str> {
        let kind = format!("one of `{}`", choices.join("`, `"));
        self.read(name, &kind, found, |value| {
            let text = value::text(value)?;
            choices.iter().find(|choice| **choice == text).copied()
        })
    }

    /// Several texts, or one where several are expected.
    pub fn texts(&self, name: &str, found: &mut Findings) -> Option<Vec<String>> {
        let (line, node) = self.get(name)?;
        match &node.value {
            Value::List(items) => items
                .iter()
                .map(|item| text(name, item.line, item, found))
                // To the end, so that everything that is wrong is told.
                .collect::<Vec<_>>()
                .into_iter()
                .collect(),
            _ => text(name, line, node, found).map(|text| vec![text]),
        }
    }

    /// The blocks in the setting `name`, or the one where several are
    /// expected.
    pub fn nodes(&self, name: &str) -> Vec<&'n Node> {
        match self.get(name).map(|(_, node)| (node, &node.value)) {
            Some((_, Value::List(items))) => items.iter().collect(),
            None | Some((_, Value::Nothing)) => Vec::new(),
            Some((node, _)) => vec![node],
        }
    }
}

/// `node`, the value of `name`, as the text that stands there. Home Assistant
/// would make `True` of `on` and `90` of `1:30`, which nobody means who writes
/// that where a text belongs.
fn text(name: &str, line: usize, node: &Node, found: &mut Findings) -> Option<String> {
    match &node.value {
        Value::Text { text, .. } => {
            let read = value::text(&node.json());
            if read.as_ref() != Some(text) {
                let what = format!("`{}` needs quotes to be a text: `\"{0}\"`", cut(text));
                found.tell(line, what);
                return None;
            }
            read
        }
        Value::Tagged { tag, .. } => {
            found.tell(line, tagged(tag));
            None
        }
        Value::Nothing => {
            found.tell(line, format!("`{name}` has no value; it has to be a text"));
            None
        }
        _ => {
            found.tell(line, format!("`{name}` has to be a text"));
            None
        }
    }
}

/// Whether there is a word with an exclamation mark in `node`, `!secret` say,
/// which is told then.
pub fn has_tag(node: &Node, found: &mut Findings) -> bool {
    let tag = node.tag();
    if let Some((line, tag)) = tag {
        found.tell(line, tagged(tag));
    }
    tag.is_some()
}

pub fn tagged(tag: &str) -> String {
    format!(
        "`{}` cannot be used here yet; write out what belongs here",
        cut(tag)
    )
}

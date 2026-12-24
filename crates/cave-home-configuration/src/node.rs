// SPDX-License-Identifier: Apache-2.0
//! What stands in a file: a tree of values that know their places.

use crate::problem::{Place, shown};
use std::fmt::{self, Debug, Formatter};
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::sync::Arc;

/// A value, and where it stands.
///
/// A value that comes from a secret or from the environment stands where a
/// file asks for it, and is in no message. The debug output has the length of
/// a text only, whatever it comes from.
#[derive(Clone)]
pub struct Node {
    pub place: Place,
    pub value: Value,
    /// Where the value comes from, if nobody is to see it, or if it is not here.
    pub(crate) origin: Option<Arc<Origin>>,
    /// What it and everything in it counts against the limit.
    pub(crate) size: usize,
    /// How many blocks stand inside one another in it.
    pub(crate) depth: usize,
}

#[derive(Clone)]
pub enum Value {
    /// Nothing behind the colon or the dash, or `null`, or `~`.
    Nothing,
    /// `plain` is a text without quotes: `on` is yes there, and a word in
    /// quotes.
    Text {
        text: String,
        plain: bool,
    },
    List(Vec<Node>),
    /// In the order of the file, no two with the same name.
    Fields(Vec<Field>),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    /// Where its name stands.
    pub place: Place,
    pub value: Node,
}

/// Where a value comes from that is not to be shown.
#[derive(Debug, PartialEq, Eq)]
pub enum Origin {
    /// `!secret`, with the name.
    Secret(String),
    /// `!env_var`, with everything behind it: the name, and perhaps a default.
    Variable(String),
    /// `!include`, with the name of the file ([`Node::of_file`]).
    File(String),
}

impl Origin {
    /// What stands in the place of the value in a message.
    pub fn shown(&self) -> String {
        match self {
            Self::Secret(name) => format!("what is in the secret `{}`", shown(name)),
            Self::Variable(words) => {
                let name = words.split_whitespace().next().unwrap_or_default();
                format!("what is in the environment variable `{}`", shown(name))
            }
            Self::File(name) => format!("what is in the file `{}`", shown(name)),
        }
    }
}

/// What a field needs, for a message about another value: `a number`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Text,
    Number,
    /// `true` or `false`.
    Bool,
    /// A whole number, from the first one to the second.
    Whole(RangeInclusive<i64>),
    /// One of these words.
    Word(Vec<&'static str>),
    /// Something else, in the words of whoever reads the value: `an address
    /// such as …`.
    Said(&'static str),
}

/// What a value counts against the limit on everything, beside its text.
pub const VALUE: usize = 64;

impl Node {
    pub(crate) fn new(place: Place, value: Value) -> Self {
        let text = match &value {
            Value::Text { text, .. } => text.len(),
            _ => 0,
        };
        Self {
            place,
            value,
            origin: None,
            size: VALUE + text,
            depth: 0,
        }
    }

    /// A list or a block at `place`, with what is in it.
    pub(crate) fn of(place: Place, value: Value) -> Self {
        let (mut size, mut depth) = (VALUE, 0);
        let mut add = |node: &Self| {
            size += node.size;
            depth = depth.max(node.depth);
        };
        match &value {
            Value::List(items) => items.iter().for_each(add),
            Value::Fields(fields) => fields.iter().for_each(|field| add(&field.value)),
            Value::Nothing | Value::Text { .. } => {}
        }
        Self {
            place,
            value,
            origin: None,
            size,
            depth: depth + 1,
        }
    }

    /// The fields of a block, none of anything else.
    pub(crate) fn into_fields(self) -> Vec<Field> {
        match self.value {
            Value::Fields(fields) => fields,
            _ => Vec::new(),
        }
    }

    /// What stands for everything in the file `name`, for whoever writes a section
    /// ([`text_of`](crate::text_of)): `!include name`. The file is not read, and
    /// nothing of it is in here. `place` is where it is asked for.
    #[must_use]
    pub fn of_file(place: &Place, name: &str) -> Self {
        Self {
            origin: Some(Arc::new(Origin::File(name.to_owned()))),
            ..Self::new(place.clone(), Value::Nothing)
        }
    }

    /// The same value, asked for in `place`. From there on it has an `origin`
    /// that is shown in its stead, and so has everything in it.
    pub(crate) fn hidden(&self, place: &Place, origin: &Arc<Origin>) -> Self {
        let hidden = |node: &Self| node.hidden(place, origin);
        let value = match &self.value {
            Value::List(items) => Value::List(items.iter().map(hidden).collect()),
            Value::Fields(fields) => {
                let fields = fields.iter().map(|field| Field {
                    name: field.name.clone(),
                    place: place.clone(),
                    value: hidden(&field.value),
                });
                Value::Fields(fields.collect())
            }
            value => value.clone(),
        };
        Self {
            place: place.clone(),
            value,
            origin: Some(origin.clone()),
            ..*self
        }
    }

    /// One list of what is in all of `nodes`, each of which can be a list or one
    /// thing. It stands where the first one does; of none there is none.
    #[must_use]
    pub fn list_of(nodes: &[&Self]) -> Option<Self> {
        let items = nodes.iter().flat_map(|node| node.items()).cloned();
        let place = nodes.first()?.place.clone();
        Some(Self::of(place, Value::List(items.collect())))
    }

    /// This block without the fields with these `names`.
    #[must_use]
    pub fn without(&self, names: &[&str]) -> Self {
        let mut node = self.clone();
        if let Value::Fields(fields) = &mut node.value {
            fields.retain(|field| !names.contains(&field.name.as_str()));
        }
        node
    }

    /// What is in a list. One thing where a list could be is a list of one,
    /// and nothing is an empty list.
    #[must_use]
    pub fn items(&self) -> &[Self] {
        match &self.value {
            Value::List(items) => items,
            Value::Nothing => &[],
            _ => std::slice::from_ref(self),
        }
    }

    /// The value of the field `name`, if this is a block that has it.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Self> {
        let Value::Fields(fields) = &self.value else {
            return None;
        };
        let found = fields.iter().find(|field| field.name == name);
        found.map(|field| &field.value)
    }

    /// The text as it stands there, with quotes or without: numbers and
    /// `true` are texts as well.
    ///
    /// # Errors
    /// It is nothing, a list or a block.
    pub fn to_text(&self) -> Result<&str, Expected> {
        match &self.value {
            Value::Text { text, .. } => Ok(text),
            _ => Err(Expected::Text),
        }
    }

    /// # Errors
    /// It is no number, or none of the finite ones.
    pub fn to_number(&self) -> Result<f64, Expected> {
        let number = self.parsed().filter(|number: &f64| number.is_finite());
        number.ok_or(Expected::Number)
    }

    /// Yes or no, in the words Home Assistant takes for that
    /// (`cv.boolean`, `helpers/config_validation.py`), with quotes or without.
    ///
    /// # Errors
    /// It is another word, or none.
    pub fn to_bool(&self) -> Result<bool, Expected> {
        let text = self.to_text().map_err(|_| Expected::Bool)?;
        match text.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "enable" => Ok(true),
            "0" | "false" | "no" | "off" | "disable" => Ok(false),
            _ => Err(Expected::Bool),
        }
    }

    /// # Errors
    /// It is no whole number, or none in `range`.
    pub fn to_whole(&self, range: RangeInclusive<i64>) -> Result<i64, Expected> {
        let number = self.parsed().filter(|number| range.contains(number));
        number.ok_or(Expected::Whole(range))
    }

    /// One of `words`, in capital letters or small ones.
    ///
    /// # Errors
    /// It is another word, or none.
    pub fn to_word(&self, words: &[&'static str]) -> Result<&'static str, Expected> {
        let text = self.to_text().map(str::trim).unwrap_or_default();
        let mut found = words.iter().filter(|word| word.eq_ignore_ascii_case(text));
        let expected = || Expected::Word(words.to_vec());
        found.next().copied().ok_or_else(expected)
    }

    /// Something with a text of its own, an address for example. `expected`
    /// says what that is.
    ///
    /// # Errors
    /// The text is none of it.
    pub fn to_parsed<T: FromStr>(&self, expected: &'static str) -> Result<T, Expected> {
        self.parsed().ok_or(Expected::Said(expected))
    }

    fn parsed<T: FromStr>(&self) -> Option<T> {
        self.to_text().ok()?.trim().parse().ok()
    }

    /// What the value is, in a message.
    pub(crate) fn shown(&self) -> String {
        match (&self.origin, &self.value) {
            (Some(origin), _) => origin.shown(),
            (_, Value::Nothing) => "nothing".to_owned(),
            (_, Value::Text { text, .. }) => format!("`{}`", shown(text)),
            (_, Value::List(_)) => "a list".to_owned(),
            (_, Value::Fields(_)) => "a block of fields".to_owned(),
        }
    }
}

impl Debug for Node {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.place)?;
        match &self.origin {
            Some(origin) => write!(f, "{origin:?}"),
            None => self.value.fmt(f),
        }
    }
}

impl Debug for Value {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => f.write_str("nothing"),
            Self::Text { text, plain } => {
                let quotes = if *plain { "without" } else { "in" };
                write!(f, "{} letters {quotes} quotes", text.chars().count())
            }
            Self::List(items) => f.debug_list().entries(items).finish(),
            Self::Fields(fields) => {
                let fields = fields.iter().map(|field| (&field.name, &field.value));
                f.debug_map().entries(fields).finish()
            }
        }
    }
}

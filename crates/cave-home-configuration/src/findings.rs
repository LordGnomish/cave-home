// SPDX-License-Identifier: Apache-2.0
//! Settings from a section, field by field, and what there is to say about
//! them.

use crate::nearest::nearest;
use crate::node::{Expected, Field, Node, Origin, Value};
use crate::problem::{MOST, Place, Problem, did_you_mean, one_of, shown};
use std::cell::RefCell;
use std::fmt::{self, Display, Formatter};

/// What is found while settings are read: what a person has to change, and
/// what there is to know.
#[derive(Debug, Default)]
pub struct Findings {
    problems: RefCell<Vec<Told>>,
    notes: RefCell<Vec<Told>>,
}

#[derive(Debug)]
struct Told {
    problem: Problem,
    /// Whether it is about something that is not there: it is told after what
    /// is, which may be the same with a slip in its name.
    is_about_nothing: bool,
}

impl Findings {
    /// Something a person has to change. `what` is a sentence without a full
    /// stop, and without anything that a [`Node`] does not show.
    pub fn problem(&self, place: &Place, what: impl Into<String>) {
        tell(&self.problems, place, what.into(), false);
    }

    /// Something a person should know, and that stops nothing.
    pub fn note(&self, place: &Place, what: impl Into<String>) {
        tell(&self.notes, place, what.into(), false);
    }

    /// What `read` makes of `node`, the value of `name`. If it needs something
    /// else, that is told.
    pub fn value<T>(
        &self,
        name: &str,
        node: &Node,
        read: impl FnOnce(&Node) -> Result<T, Expected>,
    ) -> Option<T> {
        self.value_at(name, &node.place, node, read)
    }

    fn value_at<T>(
        &self,
        name: &str,
        place: &Place,
        node: &Node,
        read: impl FnOnce(&Node) -> Result<T, Expected>,
    ) -> Option<T> {
        let expected = match read(node) {
            Ok(value) => return Some(value),
            Err(expected) => expected,
        };
        match (&node.value, &node.origin, &expected) {
            (Value::Nothing, None, _) => {
                let what = format!("there is nothing behind `{name}`; it needs {expected}");
                self.problem(place, what);
            }
            // It is more than an address, and nobody but its owner needs to see it.
            (Value::Text { text, .. }, None, _) if text.contains('@') => {
                let what = format!("`{name}` needs {expected}, not a text");
                self.problem(&node.place, what);
            }
            (Value::Text { text, .. }, None, Expected::Word(words)) => {
                let near = nearest(text.trim(), words.iter().copied());
                let instead = near.map_or_else(
                    || format!("; it can be {}", one_of(words)),
                    |near| did_you_mean(Some(near)),
                );
                let what = format!("`{name}` cannot be `{}`{instead}", shown(text));
                self.problem(&node.place, what);
            }
            // It is more than an address, and nobody but its owner needs to see it.
            (Value::Text { text, .. }, None, _) if text.contains('@') => {
                let what = format!("`{name}` needs {expected}, not a text");
                self.problem(&node.place, what);
            }
            _ => {
                let what = format!("`{name}` needs {expected}, not {}", node.shown());
                self.problem(&node.place, what);
            }
        }
        None
    }

    /// The problems, and the notes: each once, in the order of the files.
    #[must_use]
    pub fn finish(self) -> (Vec<Problem>, Vec<Problem>) {
        (
            in_order(self.problems.into_inner()),
            in_order(self.notes.into_inner()),
        )
    }
}

fn tell(list: &RefCell<Vec<Told>>, place: &Place, what: String, is_about_nothing: bool) {
    let mut list = list.borrow_mut();
    if list.len() < MOST {
        list.push(Told {
            problem: Problem::new(place, what),
            is_about_nothing,
        });
    }
}

fn in_order(mut list: Vec<Told>) -> Vec<Problem> {
    list.sort_by(|one, other| {
        let of = |told: &Told| (told.problem.place().clone(), told.is_about_nothing);
        of(one).cmp(&of(other))
    });
    crate::problem::each_once(list.into_iter().map(|told| told.problem).collect())
}

/// Whether `text` looks like the name of a field: a few small letters. Anything
/// else can be half of a key, and that is not repeated.
fn is_like_a_name(text: &str) -> bool {
    let is_small = |c: char| c.is_ascii_lowercase() || c == '_';
    text.len() <= 40 && text.chars().all(is_small)
}

impl Display for Expected {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text => f.write_str("a text"),
            Self::Number => f.write_str("a number"),
            Self::Bool => f.write_str("`true` or `false`"),
            Self::Whole(range) => {
                let (first, last) = (range.start(), range.end());
                write!(f, "a whole number from {first} to {last}")
            }
            Self::Word(words) => f.write_str(&one_of(words)),
            Self::Said(what) => f.write_str(what),
        }
    }
}

/// A block of fields that is read one by one.
///
/// It knows which fields somebody has asked for. [`finish`](Self::finish) tells
/// of all the others.
#[derive(Debug)]
pub struct Block<'n> {
    what: &'static str,
    place: &'n Place,
    /// Where all of it comes from, if nobody is to see it.
    origin: Option<&'n Origin>,
    fields: &'n [Field],
    found: &'n Findings,
    known: RefCell<Vec<&'static str>>,
}

impl Node {
    /// This value as a block of fields. `what` says what it is, with its
    /// article: `a light strip`. Nothing is a block without a field.
    ///
    /// If it is something else, that is told, and there is none.
    pub fn block<'n>(&'n self, what: &'static str, found: &'n Findings) -> Option<Block<'n>> {
        let fields = match &self.value {
            Value::Fields(fields) => fields.as_slice(),
            Value::Nothing => &[],
            _ => {
                // Which one, the line says. A person may have written anything
                // there, also what is nobody's business.
                let stands_there = match (&self.origin, &self.value) {
                    (None, Value::Text { .. }) => "a text".to_owned(),
                    _ => self.shown(),
                };
                let what = format!(
                    "{stands_there} stands where {what} is expected; it needs fields with a name \
                     and a colon"
                );
                found.problem(&self.place, what);
                return None;
            }
        };
        Some(Block {
            what,
            place: &self.place,
            origin: self.origin.as_deref(),
            fields,
            found,
            known: RefCell::default(),
        })
    }
}

impl<'n> Block<'n> {
    /// Where the block begins.
    #[must_use]
    pub const fn place(&self) -> &'n Place {
        self.place
    }

    /// The field `name` as it stands there, if it does.
    pub fn field(&self, name: &'static str) -> Option<&'n Field> {
        self.known.borrow_mut().push(name);
        self.fields.iter().find(|field| field.name == name)
    }

    /// What `read` makes of the field `name`, if it is there. If it needs
    /// something else, that is told, and there is none.
    pub fn take<T>(
        &self,
        name: &'static str,
        read: impl FnOnce(&Node) -> Result<T, Expected>,
    ) -> Option<T> {
        let field = self.field(name)?;
        self.found.value_at(name, &field.place, &field.value, read)
    }

    /// The same for a field that has to be there: it is told if it is not.
    pub fn needed<T>(
        &self,
        name: &'static str,
        read: impl FnOnce(&Node) -> Result<T, Expected>,
    ) -> Option<T> {
        if self.field(name).is_none() {
            let what = format!("{} needs `{name}`", self.what);
            tell(&self.found.problems, self.place, what, true);
        }
        self.take(name, read)
    }

    /// These fields are right, and the home does nothing with them yet.
    pub fn unused(&self, names: &[&'static str]) {
        for name in names {
            if let Some(field) = self.field(name) {
                let what = format!("`{name}` of {} is not used yet", self.what);
                self.found.note(&field.place, what);
            }
        }
    }

    /// Tells of the fields that nobody has asked for: there are none like that.
    pub fn finish(self) {
        let known = self.known.into_inner();
        for field in self.fields {
            if known.contains(&field.name.as_str()) {
                continue;
            }
            let near = did_you_mean(nearest(&field.name, known.iter().copied()));
            let what = match self.origin {
                None if near.is_empty() && !is_like_a_name(&field.name) => {
                    format!("this is not a field of {}", self.what)
                }
                None => format!(
                    "`{}` is not a field of {}{near}",
                    shown(&field.name),
                    self.what
                ),
                Some(origin) => format!(
                    "{} has a field that {} does not have{near}",
                    origin.shown(),
                    self.what
                ),
            };
            self.found.problem(&field.place, what);
        }
    }
}

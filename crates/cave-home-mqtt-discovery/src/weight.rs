// SPDX-License-Identifier: Apache-2.0
//! What a device says about a thing besides its state, and how much of it is
//! kept.

use crate::announcement::Id;
use serde_json::{Map, Value};

/// How much of the memory it takes one thing can have, roughly in bytes.
const MOST: usize = 64 * 1024;

/// What a value takes, whatever is in it, and what a map takes for each few
/// names in it.
const VALUE: usize = 32;
const NAMES: usize = 640;
const FEW: usize = 6;

/// The room there still is for what one thing says.
pub struct Room {
    left: usize,
    /// How many names there are in it.
    names: usize,
}

impl Room {
    pub const fn new() -> Self {
        Self {
            left: MOST,
            names: 0,
        }
    }

    /// Take `value` with its `name` in, if there is room for it.
    pub fn takes(&mut self, name: &str, value: &Value) -> bool {
        let first = self.names % FEW == 0;
        self.names += 1;
        (!first || self.has(NAMES)) && self.has(name.len()) && self.has_value(value)
    }

    /// The same for all there is in `map`.
    pub fn takes_all(&mut self, map: &Map<String, Value>) -> bool {
        map.iter().all(|(name, value)| self.takes(name, value))
    }

    fn has(&mut self, weight: usize) -> bool {
        let left = self.left.checked_sub(weight);
        self.left = left.unwrap_or(0);
        left.is_some()
    }

    /// It ends as soon as there is no room any more.
    fn has_value(&mut self, value: &Value) -> bool {
        self.has(VALUE)
            && match value {
                Value::String(text) => self.has(text.len()),
                Value::Array(list) => list.iter().all(|value| self.has_value(value)),
                Value::Object(map) => {
                    self.has(NAMES * map.len().div_ceil(FEW))
                        && map
                            .iter()
                            .all(|(name, value)| self.has(name.len()) && self.has_value(value))
                }
                _ => true,
            }
    }
}

/// Whether `name` with `value` says that something is a password. Only a text
/// can be one, and says so itself.
pub fn is_of_a_password(name: &str, value: &Value) -> bool {
    name == "mode" && value.as_str() == Some("password")
}

/// What a thing takes in the home whatever it says: its name, its place, its
/// device.
const THING: usize = 8 * 1024;

/// In how many places something it can be set to is kept, the options of a
/// choice say, and in how many the rest. Tried out with a hundred things of each
/// kind.
const COPIES_OF_A_WORD: usize = 8;
const COPIES: usize = 2;

/// How much of the memory the thing `id` takes that is announced at `topic` with
/// `fields`, roughly in bytes. Its place is kept as often as a word.
pub fn of(topic: &str, id: &Id, fields: &Map<String, Value>) -> usize {
    THING + COPIES_OF_A_WORD * (topic.len() + id.1.len()) + of_all(fields)
}

fn of_all(fields: &Map<String, Value>) -> usize {
    let each = |(name, value): (&String, &Value)| COPIES * name.len() + of_value(value, COPIES);
    fields.iter().map(each).sum()
}

fn of_value(value: &Value, copies: usize) -> usize {
    let own = match value {
        Value::String(text) => copies * text.len(),
        Value::Array(list) => {
            let each = list.iter().map(|value| of_value(value, COPIES_OF_A_WORD));
            each.sum()
        }
        Value::Object(map) => of_all(map),
        _ => 0,
    };
    copies * (VALUE + 8) + own
}

// SPDX-License-Identifier: Apache-2.0
//! The table that says which topic of a bridge is which value of a heat pump,
//! and which one takes a command.
//!
//! It is a part of the settings, for any bridge that names its topics. For
//! `Open3E` there is a ready one ([`Open3e`](super::open3e::Open3e)).

use super::entities::{in_form, one_line};
use super::point::{Form, Limits, Point, Takes, Value, What, plain};
use serde::Deserialize;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use thiserror::Error;

/// A heat pump that a bridge brings to the broker of the home.
///
/// It is read from the settings. This one says its temperatures in tenths of a
/// degree, all in one message, and takes the wish of the electricity supply:
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let table: cave_home_hvac::home::Table = serde_json::from_str(r#"{
///     "id": "cellar",
///     "name": "Heat pump",
///     "online": { "topic": "cellar/online", "yes": "true" },
///     "values": [
///         { "value": "outside_temperature", "topic": "cellar/state", "field": "outside", "times": 0.1 },
///         {
///             "value": "hot_water_target", "topic": "cellar/state", "field": "water.set", "times": 0.1,
///             "command": { "topic": "cellar/set", "payload": "{\"water\":{value}}", "min": 10, "max": 60 }
///         },
///         {
///             "value": "smart_grid", "topic": "cellar/sg",
///             "words": { "1": "blocked", "2": "normal", "3": "recommended", "4": "forced" },
///             "command": { "topic": "cellar/sg/set" }
///         }
///     ]
/// }"#)?;
/// table.check()?;
/// # Ok(())
/// # }
/// ```
///
/// The names of the values are those of [`What`] in small letters with `_`. What
/// the broker has kept of a topic counts as well: a bridge that says things only
/// when they change has them kept.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    /// What tells it from every other heat pump, for ever: a serial number, or
    /// a word that does not change.
    pub id: String,
    /// What the household calls it.
    #[serde(default = "heat_pump")]
    pub name: String,
    #[serde(default)]
    pub maker: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Where the bridge says whether it is there.
    #[serde(default)]
    pub online: Option<Online>,
    /// Where the bridge says that a command was not carried out.
    #[serde(default)]
    pub trouble: Option<String>,
    /// How many minutes may pass without a word until the heat pump counts as
    /// gone.
    #[serde(default = "a_quarter_of_an_hour")]
    pub silence_minutes: u32,
    pub values: Vec<Entry>,
}

fn heat_pump() -> String {
    "Heat pump".to_owned()
}

const fn a_quarter_of_an_hour() -> u32 {
    15
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Online {
    pub topic: String,
    #[serde(default = "online")]
    pub yes: String,
}

fn online() -> String {
    "online".to_owned()
}

/// One value: where it is said, and how.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub value: What,
    /// Which circuit or compressor, from 0.
    #[serde(default)]
    pub part: u8,
    pub topic: String,
    /// The name in a message of several values, with points between names:
    /// `Mode.Text`. A bridge may as well say it on a topic of its own below:
    /// `<topic>/Mode/Text`. `*` stands for all entries of a list.
    #[serde(default)]
    pub field: Option<String>,
    /// What the bridge says, and what that is here: `De-icing` is
    /// `defrosting`. What is not in there is unknown, if there is anything. A
    /// `program` that is `none` belongs to a circuit that the house does not
    /// have.
    #[serde(default)]
    pub words: BTreeMap<String, String>,
    /// A number is multiplied by this.
    #[serde(default = "one")]
    pub times: f64,
    /// Another field that says whether the sensor is all right, and how.
    #[serde(default)]
    pub healthy: Option<Healthy>,
    #[serde(default)]
    pub ask: Option<Ask>,
    #[serde(default)]
    pub command: Option<CommandTo>,
}

const fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Healthy {
    pub field: String,
    pub says: String,
}

/// How to have the bridge say a value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub topic: String,
    pub payload: String,
    /// How many seconds it may be old.
    #[serde(default = "a_minute")]
    pub every: u32,
}

const fn a_minute() -> u32 {
    60
}

/// How to set a value.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandTo {
    pub topic: String,
    /// The message, with `{value}` where the value goes.
    #[serde(default = "the_value")]
    pub payload: String,
    /// The messages for single words: `on` and `off`, or a mode.
    #[serde(default)]
    pub payloads: BTreeMap<String, String>,
    /// The limits of a number.
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default = "one")]
    pub step: f64,
}

/// The word for the programme of a circuit that the device could have and the
/// house does not. Nothing of such a circuit is shown.
pub const UNUSED: &str = "none";

/// Where the value goes in a message.
pub const VALUE: &str = "{value}";

fn the_value() -> String {
    VALUE.to_owned()
}

/// What is wrong with a table, for the person who writes it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TableError {
    #[error("a heat pump needs an `id`")]
    NoId,
    #[error("two heat pumps have the `id` `{0}`")]
    TwoWithOneId(String),
    #[error("`{0}` has no topic")]
    NoTopic(String),
    #[error("`{0}` is in the table twice")]
    Twice(String),
    #[error("`{0}` takes a number, so its command needs a `min` below its `max`")]
    NoLimits(String),
    #[error("`{0}` is not something a heat pump can be told")]
    NotToBeSet(String),
    #[error("the command for `{0}` says nowhere which value it is for")]
    NoValue(String),
}

/// The point as it is written in a table.
fn written(entry: &Entry) -> String {
    let what = serde_json::to_value(entry.value).unwrap_or_default();
    let what = what.as_str().unwrap_or_default();
    if entry.part == 0 {
        what.to_owned()
    } else {
        format!("{what} of part {}", entry.part)
    }
}

impl Table {
    /// Whether it makes sense.
    ///
    /// # Errors
    /// What is wrong with it.
    pub fn check(&self) -> Result<(), TableError> {
        if self.id.trim().is_empty() {
            return Err(TableError::NoId);
        }
        for (place, entry) in self.values.iter().enumerate() {
            let is_same = |other: &Entry| other.point() == entry.point();
            if self.values[..place].iter().any(is_same) {
                return Err(TableError::Twice(written(entry)));
            }
            entry.check()?;
        }
        Ok(())
    }
}

/// What the heat pump can be told at all.
const fn can_be_set(what: What) -> bool {
    matches!(
        what,
        What::WantedTemperature
            | What::Mode
            | What::Program
            | What::ComfortTemperature
            | What::EcoTemperature
            | What::NormalTemperature
            | What::ReducedTemperature
            | What::HotWaterTarget
            | What::HotWaterOnce
            | What::Quiet
            | What::SmartGrid
    )
}

impl Entry {
    pub(super) const fn point(&self) -> Point {
        self.value.of(self.part)
    }

    fn check(&self) -> Result<(), TableError> {
        if self.topic.is_empty() {
            return Err(TableError::NoTopic(written(self)));
        }
        let Some(command) = &self.command else {
            return Ok(());
        };
        if command.topic.is_empty() {
            return Err(TableError::NoTopic(written(self)));
        }
        if !can_be_set(self.value) {
            return Err(TableError::NotToBeSet(written(self)));
        }
        if self.value.form() == Form::Number {
            let is_a_range =
                matches!((command.min, command.max), (Some(min), Some(max)) if min < max);
            if !is_a_range {
                return Err(TableError::NoLimits(written(self)));
            }
        }
        if command.payloads.is_empty() && !command.payload.contains(VALUE) {
            return Err(TableError::NoValue(written(self)));
        }
        Ok(())
    }

    /// What the device takes for it.
    pub(super) fn takes(&self) -> Option<Takes> {
        let command = self.command.as_ref()?;
        Some(match self.value.form() {
            Form::Number => Takes::Number(Limits {
                min: command.min?,
                max: command.max?,
                step: command.step,
            }),
            Form::Yes => Takes::Yes,
            Form::Text => {
                let words = if command.payloads.is_empty() {
                    self.words.values().collect::<Vec<_>>()
                } else {
                    command.payloads.keys().collect()
                };
                let mut words: Vec<String> = words.into_iter().cloned().collect();
                words.sort();
                words.dedup();
                Takes::Words(words)
            }
        })
    }

    /// The value in `said`, a word or a number of the bridge.
    pub(super) fn read(&self, said: &str) -> Option<Value> {
        let said = said.trim();
        let form = self.value.form();
        if self.words.is_empty() {
            return match in_form(form, said)? {
                Value::Number(number) => self.sensible(number * self.times).map(Value::Number),
                other => Some(other),
            };
        }
        let known = self.words.iter().find(|(word, _)| is_same(word, said));
        in_form(form, known?.1)
    }

    /// A number that a heat pump can mean. A sensor that is not connected says
    /// something far beyond.
    fn sensible(&self, number: f64) -> Option<f64> {
        let is_sensible = if self.value.is_temperature() {
            (-60.0..=150.0).contains(&number)
        } else {
            number.is_finite() && (number >= 0.0 || self.value == What::CurveShift)
        };
        // 204 tenths are 20.4 and not 20.400000000000002.
        is_sensible.then_some((number * 1000.0).round() / 1000.0)
    }

    /// The message that sets `value`.
    pub(super) fn message(&self, value: &Value) -> Option<(String, String)> {
        let command = self.command.as_ref()?;
        let word = match value {
            Value::Number(number) => plain(number / self.times),
            Value::Yes(true) => "on".to_owned(),
            Value::Yes(false) => "off".to_owned(),
            Value::Text(text) => text.clone(),
        };
        if let Some(payload) = command.payloads.get(&word) {
            return Some((command.topic.clone(), payload.clone()));
        }
        if !command.payloads.is_empty() && !matches!(value, Value::Number(_)) {
            return None;
        }
        // The word the bridge has for it.
        let theirs = self.words.iter().find(|(_, ours)| **ours == word);
        let theirs = theirs.map_or(word.as_str(), |(theirs, _)| theirs);
        Some((
            command.topic.clone(),
            command.payload.replace(VALUE, theirs),
        ))
    }
}

/// Whether two words of a bridge are the same: 2 and 2.0 are the same number.
pub fn is_same(one: &str, other: &str) -> bool {
    let number = |text: &str| text.trim().parse::<f64>().ok().map(plain);
    one.trim().eq_ignore_ascii_case(other.trim())
        || number(one).is_some_and(|one| Some(one) == number(other))
}

/// What is at `path` in `json`, as text: `Mode.Text`, or `List.*.Name` for all
/// names in a list.
pub fn at(json: &Json, path: &str) -> Option<String> {
    let (first, rest) = path
        .split_once('.')
        .map_or((path, None), |(first, rest)| (first, Some(rest)));
    if first == "*" {
        let all = json.as_array()?.iter().take(16);
        let all: Vec<String> = all
            .filter_map(|one| rest.map_or_else(|| word(one), |rest| at(one, rest)))
            .collect();
        return Some(all.join(", "));
    }
    let found = json.get(first)?;
    rest.map_or_else(|| word(found), |rest| at(found, rest))
}

/// A single value as text.
fn word(json: &Json) -> Option<String> {
    match json {
        Json::String(text) => Some(one_line(text)),
        Json::Number(number) => Some(number.to_string()),
        Json::Bool(yes) => Some(yes.to_string()),
        _ => None,
    }
}

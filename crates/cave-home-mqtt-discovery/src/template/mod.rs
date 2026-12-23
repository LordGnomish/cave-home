// SPDX-License-Identifier: Apache-2.0
//! The templates of an announcement: how a value is read out of what a device
//! says, and how a command is put together for it.
//!
//! The engine is the one of cave-home-automation, `minijinja`. It is set up
//! here once more because the templates come from devices and not from the
//! household, and that asks for two things
//! [`Template`](cave_home_automation::Template) cannot give:
//!
//! - **A limit.** Anybody who can announce a device can send a template. One
//!   that is too long is not used ([`MAX_LENGTH`]), each ends after a number
//!   of steps ([`STEPS`]), and before it runs it is known how much it can
//!   make out of the message it is given ([`check`]).
//! - **An error where Home Assistant has one.** `float` of a text that is no
//!   number, and a comparison with something the message does not have, give
//!   no answer instead of 0 and `False`. A lamp that has said half of its
//!   state does not go off with it.
//!
//! A template cannot see the home: no states, no rooms, no time. One that asks
//! for something the hub does not have is not used at all.

mod check;
mod filters;
mod tokens;

pub use check::Fault;
use check::{Checked, Size, check};
use minijinja::value::Kwargs;
use minijinja::{Environment, Error, ErrorKind, UndefinedBehavior, Value};
use serde_json::Value as Json;
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, LazyLock};

/// The most bytes a template can have.
pub const MAX_LENGTH: usize = 4096;

/// The steps after which a template ends without a result. One that reads a
/// value takes about ten.
const STEPS: u64 = 10_000;

/// The most bytes a template can make out of a message on the way to its
/// result, worked out before it runs.
const MAX_MADE: u64 = 4 * 1024 * 1024;

/// The most bytes a result can have.
const MAX_RESULT: usize = 256 * 1024;

/// Filters a template can use.
const FILTERS: [&str; 40] = [
    "abs",
    "add",
    "average",
    "bool",
    "capitalize",
    "count",
    "d",
    "default",
    "dictsort",
    "first",
    "float",
    "format",
    "from_json",
    "iif",
    "int",
    "is_number",
    "items",
    "join",
    "last",
    "length",
    "list",
    "lower",
    "map",
    "max",
    "min",
    "multiply",
    "reject",
    "replace",
    "reverse",
    "round",
    "select",
    "sort",
    "split",
    "string",
    "sum",
    "title",
    "to_json",
    TO_JSON_SPACED,
    "trim",
    "upper",
];
/// Functions a template can use.
const FUNCTIONS: [&str; 7] = ["bool", "float", "iif", "int", "is_number", "max", "min"];
/// Tests a template can use.
const TESTS: [&str; 19] = [
    "defined",
    "undefined",
    "none",
    "true",
    "false",
    "number",
    "integer",
    "float",
    "string",
    "sequence",
    "iterable",
    "mapping",
    "boolean",
    "odd",
    "even",
    "eq",
    "ne",
    "in",
    "is_number",
];
/// Methods of texts, lists and maps a template can use.
const METHODS: [&str; 12] = [
    "get",
    "items",
    "keys",
    "values",
    "lower",
    "upper",
    "strip",
    "split",
    "startswith",
    "endswith",
    "replace",
    "title",
];

/// The filter of Jinja for JSON, which has a space behind each comma. The one
/// of Home Assistant, `to_json`, has none.
const TO_JSON_SPACED: &str = "tojson";

/// What a device has said on one topic.
pub struct Said<'m> {
    pub text: &'m str,
    /// Whether the broker had kept it for later.
    pub is_kept: bool,
    json: OnceCell<Option<Parsed>>,
}

struct Parsed {
    json: Json,
    value: Value,
    /// The bytes of the longest text or list in it.
    longest: u64,
}

impl<'m> Said<'m> {
    pub const fn new(text: &'m str, is_kept: bool) -> Self {
        Self {
            text,
            is_kept,
            json: OnceCell::new(),
        }
    }

    /// What it says if it is JSON. Everybody who asks gets the same one: the
    /// parts of a device often report on one topic.
    pub fn json(&self) -> Option<&Json> {
        self.parsed().map(|parsed| &parsed.json)
    }

    fn parsed(&self) -> Option<&Parsed> {
        let parse = || {
            let json: Json = serde_json::from_str(self.text).ok()?;
            Some(Parsed {
                value: Value::from_serialize(&json),
                longest: longest(&json),
                json,
            })
        };
        self.json.get_or_init(parse).as_ref()
    }
}

/// The bytes of the longest text or list in `json`, roughly.
fn longest(json: &Json) -> u64 {
    match json {
        Json::Null | Json::Bool(_) => 5,
        Json::Number(_) => 25,
        Json::String(text) => u64::try_from(text.len()).unwrap_or(u64::MAX),
        Json::Array(list) => {
            let own = u64::try_from(list.len()).unwrap_or(u64::MAX);
            own.max(list.iter().map(longest).max().unwrap_or_default())
        }
        Json::Object(map) => map.values().map(longest).max().unwrap_or_default(),
    }
}

/// Why a template has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoResult {
    /// It needs something the message does not have.
    Missing,
    /// It does something with a value that cannot be done with it, or takes
    /// too many steps.
    Failed,
}

/// Names and values a template can use besides the message.
pub type Variables = BTreeMap<&'static str, Value>;

/// A template that can be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// What the engine reads, or the text itself if there is nothing in it to
    /// calculate.
    source: Arc<str>,
    /// `None` if there is nothing to calculate.
    size: Option<(Size, bool)>,
}

impl Template {
    /// The template `text`, which can use the names `own` as well.
    ///
    /// # Errors
    /// It cannot be used.
    pub fn new(text: &str, own: &[&str]) -> Result<Self, Fault> {
        let text = text.trim();
        if text.len() > MAX_LENGTH {
            return Err(Fault::Large);
        }
        if !["{{", "{%", "{#"].iter().any(|sign| text.contains(sign)) {
            return Ok(Self {
                source: text.into(),
                size: None,
            });
        }
        let Checked {
            source,
            size,
            reads_all,
        } = check(text, own)?;
        // Read once now, so that one with a mistake is found now.
        ENGINE
            .template_from_str(&source)
            .map_err(|_| Fault::Broken)?;
        Ok(Self {
            source: source.into(),
            size: Some((size, reads_all)),
        })
    }

    /// What it makes of the message `said`.
    ///
    /// # Errors
    /// It has no result for it.
    pub fn read(&self, said: &Said<'_>, mut variables: Variables) -> Result<String, NoResult> {
        let Some((size, reads_all)) = self.size else {
            return Ok(self.source.to_string());
        };
        let length = u64::try_from(said.text.len()).unwrap_or(u64::MAX);
        let parsed = said.parsed();
        let longest = if reads_all {
            length
        } else {
            parsed.map_or(0, |parsed| parsed.longest)
        };
        let made = size
            .copies
            .saturating_mul(length)
            .saturating_add(size.repeated.saturating_mul(longest));
        if made > MAX_MADE {
            return Err(NoResult::Failed);
        }
        variables.insert("value", Value::from(said.text));
        if let Some(parsed) = parsed {
            variables.insert("value_json", parsed.value.clone());
        }
        self.run(variables)
    }

    /// What it makes of `value`, for a command.
    ///
    /// # Errors
    /// It has no result for it.
    pub fn write(&self, value: Value, mut variables: Variables) -> Result<String, NoResult> {
        if self.size.is_none() {
            return Ok(self.source.to_string());
        }
        variables.entry("value").or_insert(value);
        self.run(variables)
    }

    fn run(&self, variables: Variables) -> Result<String, NoResult> {
        let template = ENGINE
            .template_from_str(&self.source)
            .map_err(|_| NoResult::Failed)?;
        let mut result = Limited(Vec::new());
        template
            .render_captured_to(variables, &mut result)
            .map_err(|error| no_result(&error))?;
        let text = String::from_utf8(result.0).map_err(|_| NoResult::Failed)?;
        Ok(text.trim().to_owned())
    }
}

/// Text up to [`MAX_RESULT`] bytes.
struct Limited(Vec<u8>);

impl io::Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > MAX_RESULT {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What `error` of the engine means here.
fn no_result(error: &Error) -> NoResult {
    let is_missing = error.kind() == ErrorKind::UndefinedError
        // `value_json.x + 1` without an x: the engine names the kinds of both.
        || error.kind() == ErrorKind::InvalidOperation
            && error
                .detail()
                .is_some_and(|detail| detail.contains("undefined"));
    if is_missing {
        NoResult::Missing
    } else {
        NoResult::Failed
    }
}

/// The engine with everything a template can use. There is nothing in it a
/// template could change, so all of them share it.
static ENGINE: LazyLock<Environment<'static>> = LazyLock::new(|| {
    let mut engine = Environment::empty();
    engine.set_undefined_behavior(UndefinedBehavior::Lenient);
    engine.set_fuel(Some(STEPS));
    engine.set_recursion_limit(50);
    engine.set_formatter(|out, _, value| {
        out.write_str(&crate::text::value(value))
            .map_err(Error::from)
    });
    filters::add_to(&mut engine);
    engine
});

/// The value given by the name `name` or as the argument `place`.
fn option(
    arguments: &[Value],
    place: usize,
    named: &Kwargs,
    name: &str,
) -> Result<Option<Value>, Error> {
    if let Some(value) = named.get::<Option<Value>>(name)? {
        return Ok(Some(value));
    }
    Ok(arguments.get(place).cloned())
}

#[cfg(test)]
mod tests;

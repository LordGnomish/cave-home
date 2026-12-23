// SPDX-License-Identifier: Apache-2.0
//! A lock (`components/mqtt/lock.py`, `components/lock/__init__.py`).

use super::{Around, Kind, Look, Told, heard, is_assumed, worded};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use minijinja::Value;
use regex::{Regex, RegexBuilder};

/// It can be asked to pull its latch.
const OPEN: u32 = 1;

/// The most bytes the search for a code takes, whatever the device wants its
/// codes to look like.
const MAX_PATTERN: usize = 64 * 1024;

/// How a lock can be, in the order in which a word is looked up: two states
/// can have the same one.
const STATES: [(&str, &str, &str); 7] = [
    ("state_jammed", "JAMMED", "jammed"),
    ("state_opening", "OPENING", "opening"),
    ("state_locking", "LOCKING", "locking"),
    ("state_open", "OPEN", "open"),
    ("state_unlocking", "UNLOCKING", "unlocking"),
    ("state_locked", "LOCKED", "locked"),
    ("state_unlocked", "UNLOCKED", "unlocked"),
];

#[derive(Clone)]
pub struct Lock {
    command_topic: String,
    command_template: Option<Template>,
    /// The word to lock it, and the one to unlock it.
    shut: String,
    unlock: String,
    /// `None` if it has no latch to pull.
    open: Option<String>,
    /// How a code has to look, as the device says it, and as it is searched.
    code: Option<(String, Regex)>,
    state_topic: Option<String>,
    template: Option<Template>,
    /// What the device says for a state it does not know.
    reset: String,
    /// What it says for each of [`STATES`].
    words: [String; 7],
    is_assumed: bool,
    state: Option<&'static str>,
}

impl Kind for Lock {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["changed_by", "code_format"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let mut words: [String; 7] = Default::default();
        for (word, (field, default, _)) in words.iter_mut().zip(STATES) {
            *word = fields.text_or(field, default)?;
        }
        let code = fields
            .get("code_format")
            .map(|pattern| {
                let pattern = pattern.as_str()?;
                // From the beginning of the code, as Python's `match`.
                let code = RegexBuilder::new(&format!("^(?:{pattern})"))
                    .size_limit(MAX_PATTERN)
                    .build();
                Some((pattern.to_owned(), code.ok()?))
            })
            .map(|code| code.ok_or(Problem::Value("code_format")))
            .transpose()?;
        let state_topic = fields.heard_on("state_topic")?;
        let is_assumed = is_assumed(fields, state_topic.as_ref())?;
        Ok(Self {
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template_with("command_template", &["code"])?,
            shut: fields.text_or("payload_lock", "LOCK")?,
            unlock: fields.text_or("payload_unlock", "UNLOCK")?,
            open: fields.text("payload_open")?,
            code,
            state_topic,
            template: fields.template("value_template")?,
            reset: fields.text_or("payload_reset", "None")?,
            words,
            is_assumed,
            // Home Assistant assumes that nobody has locked it.
            state: is_assumed.then_some("unlocked"),
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        if text.trim().is_empty() {
            return None;
        }
        self.state = if text == self.reset {
            None
        } else {
            let place = self.words.iter().position(|word| *word == text)?;
            Some(STATES[place].2)
        };
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.state)
            .with("supported_features", self.open.as_ref().map_or(0, |_| OPEN))
            .with_some(
                "code_format",
                self.code.as_ref().map(|(format, _)| &**format),
            )
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let (word, code, state) = match wish {
            Wish::Lock { code } => (&self.shut, code, "locked"),
            Wish::Unlock { code } => (&self.unlock, code, "unlocked"),
            Wish::Unlatch { code } => (
                self.open.as_ref().ok_or(AskError::NotSupported)?,
                code,
                "open",
            ),
            _ => return Err(AskError::NotSupported),
        };
        if let Some((_, format)) = &self.code {
            if !format.is_match(code.as_deref().unwrap_or_default()) {
                return Err(AskError::Code);
            }
        }
        let code = code.as_deref().filter(|code| !code.is_empty());
        let own = [("code", code.map_or_else(|| Value::from(()), Value::from))];
        let payload = worded(self.command_template.as_ref(), &**word, around, own)?;
        if self.is_assumed {
            self.state = Some(state);
        }
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.state = before.state.or(self.state);
    }
}

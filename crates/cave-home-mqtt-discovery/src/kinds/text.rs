// SPDX-License-Identifier: Apache-2.0
//! A text that can be written on a device (`components/mqtt/text.py`,
//! `components/text/__init__.py`).

use super::{Around, Kind, Look, Told, form, heard, is_assumed, worded};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use regex::Regex;

/// No state in the home is longer, in characters.
const LONGEST: u32 = 255;

#[derive(Clone)]
pub struct Text {
    mode: &'static str,
    least: u32,
    most: u32,
    /// How it has to look, as the device says it, and as it is searched.
    pattern: Option<(String, Regex)>,
    command_topic: String,
    command_template: Option<Template>,
    state_topic: Option<String>,
    template: Option<Template>,
    is_assumed: bool,
    value: Option<String>,
}

impl Kind for Text {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["max", "min", "mode", "pattern"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let least = fields.count("min", 0)?.unwrap_or(0);
        let most = fields.count("max", 0)?.unwrap_or(LONGEST);
        if least > most {
            return Err(Problem::NotTogether("min", "max"));
        }
        if most > LONGEST {
            return Err(Problem::Value("max"));
        }
        let mode = match fields.text("mode")?.as_deref() {
            None | Some("text") => "text",
            Some("password") => "password",
            Some(_) => return Err(Problem::Value("mode")),
        };
        let pattern = fields.get("pattern").map(|pattern| {
            let pattern = pattern.as_str()?;
            Some((pattern.to_owned(), form(pattern)?))
        });
        let state_topic = fields.heard_on("state_topic")?;
        Ok(Self {
            mode,
            least,
            most,
            pattern: pattern
                .map(|pattern| pattern.ok_or(Problem::Value("pattern")))
                .transpose()?,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template("command_template")?,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            template: fields.template("value_template")?,
            value: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        self.value = Some(text)
            .filter(|text| self.takes(text))
            .or_else(|| self.value.take());
        Some(())
    }

    fn look(&self) -> Look {
        let pattern = self.pattern.as_ref().map(|(pattern, _)| &**pattern);
        Look::new(self.value.clone())
            .with("mode", self.mode)
            .with("min", self.least)
            .with("max", self.most)
            .with("pattern", pattern)
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Text(text) = wish else {
            return Err(AskError::NotSupported);
        };
        if !self.takes(text) {
            return Err(AskError::Value);
        }
        let payload = worded(self.command_template.as_ref(), &**text, around, [])?;
        if self.is_assumed {
            self.value = Some(text.clone());
        }
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        let value = before.value.as_ref();
        self.value = value.filter(|value| self.takes(value)).cloned();
    }
}

impl Text {
    fn takes(&self, text: &str) -> bool {
        let length = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
        let pattern = self.pattern.as_ref();
        (self.least..=self.most).contains(&length)
            && pattern.is_none_or(|(_, form)| form.is_match(text))
    }
}

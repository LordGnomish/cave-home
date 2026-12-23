// SPDX-License-Identifier: Apache-2.0
//! A choice between options (`components/mqtt/select.py`,
//! `components/select/__init__.py`).

use super::{Around, Kind, Look, Told, heard, is_assumed, worded};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};

#[derive(Clone)]
pub struct Select {
    options: Vec<String>,
    command_topic: String,
    command_template: Option<Template>,
    state_topic: Option<String>,
    template: Option<Template>,
    is_assumed: bool,
    chosen: Option<String>,
}

impl Kind for Select {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["options"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let state_topic = fields.heard_on("state_topic")?;
        Ok(Self {
            options: needed("options", fields.texts("options")?)?,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template("command_template")?,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            template: fields.template("value_template")?,
            chosen: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        self.chosen = if text.eq_ignore_ascii_case("none") {
            None
        } else if !text.trim().is_empty() && self.options.contains(&text) {
            Some(text)
        } else {
            return None;
        };
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.chosen.clone())
            .with("options", self.options.clone())
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Choose(option) = wish else {
            return Err(AskError::NotSupported);
        };
        if !self.options.contains(option) {
            return Err(AskError::Value);
        }
        let payload = worded(self.command_template.as_ref(), &**option, around, [])?;
        if self.is_assumed {
            self.chosen = Some(option.clone());
        }
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        let chosen = before.chosen.clone();
        self.chosen = chosen.filter(|chosen| self.options.contains(chosen));
    }
}

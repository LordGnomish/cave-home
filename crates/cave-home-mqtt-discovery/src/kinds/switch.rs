// SPDX-License-Identifier: Apache-2.0
//! A switch (`components/mqtt/switch.py`).

use super::{Around, Kind, Look, NOTHING, Told, heard, is_assumed, worded};
use crate::classes;
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};

#[derive(Clone)]
pub struct Switch {
    class: Option<&'static str>,
    command_topic: String,
    command_template: Option<Template>,
    /// What the device is told.
    on: String,
    off: String,
    state_topic: Option<String>,
    template: Option<Template>,
    /// What the device says.
    says_on: String,
    says_off: String,
    is_assumed: bool,
    is_on: Option<bool>,
}

impl Kind for Switch {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let on = fields.text_or("payload_on", "ON")?;
        let off = fields.text_or("payload_off", "OFF")?;
        // An empty text counts as if there were none.
        let says = |state: Option<String>, word: &String| {
            state
                .filter(|state| !state.is_empty())
                .unwrap_or_else(|| word.clone())
        };
        let state_topic = fields.heard_on("state_topic")?;
        Ok(Self {
            class: fields.one_of("device_class", &classes::SWITCH)?,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template("command_template")?,
            template: fields.template("value_template")?,
            says_on: says(fields.text("state_on")?, &on),
            says_off: says(fields.text("state_off")?, &off),
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            on,
            off,
            is_on: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        self.is_on = match &*text {
            NOTHING => None,
            text if text == self.says_off => Some(false),
            text if text == self.says_on => Some(true),
            _ => return None,
        };
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.is_on.map(|is_on| if is_on { "on" } else { "off" }))
            .with_some("device_class", self.class)
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let is_on = match wish {
            Wish::TurnOn(_) => true,
            Wish::TurnOff { .. } => false,
            Wish::Toggle => self.is_on != Some(true),
            _ => return Err(AskError::NotSupported),
        };
        let word = if is_on { &self.on } else { &self.off };
        let payload = worded(self.command_template.as_ref(), &**word, around, [])?;
        if self.is_assumed {
            self.is_on = Some(is_on);
        }
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.is_on = before.is_on;
    }
}

// SPDX-License-Identifier: Apache-2.0
//! A button in the home that a device waits for (`components/mqtt/button.py`).

use super::{Around, Kind, Look, Told, worded};
use crate::classes;
use crate::fields::{Fields, Problem, needed};
use crate::moments::{self, Digits};
use crate::template::Template;
use crate::wish::{AskError, Wish};

#[derive(Clone)]
pub struct Button {
    class: Option<&'static str>,
    command_topic: String,
    command_template: Option<Template>,
    press: String,
    /// When it was pressed last.
    pressed: Option<String>,
}

impl Kind for Button {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        Ok(Self {
            class: fields.one_of("device_class", &classes::BUTTON)?,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template("command_template")?,
            press: fields.text_or("payload_press", "PRESS")?,
            pressed: None,
        })
    }

    fn look(&self) -> Look {
        Look::new(self.pressed.clone()).with_some("device_class", self.class)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        if *wish != Wish::Press {
            return Err(AskError::NotSupported);
        }
        let payload = worded(self.command_template.as_ref(), &*self.press, around, [])?;
        self.pressed = Some(moments::write_utc(around.time, Digits::AsNeeded));
        Ok(vec![(self.command_topic.clone(), payload)])
    }
}

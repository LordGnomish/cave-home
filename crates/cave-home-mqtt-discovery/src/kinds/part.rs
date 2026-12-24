// SPDX-License-Identifier: Apache-2.0
//! What several kinds are made of: a part with topics and templates of its own,
//! a switch next to it, and scales.

use super::{Around, Told, heard, worded};
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template};
use crate::text;
use crate::wish::AskError;
use minijinja::Value;
use serde_json::{Value as Json, json};

/// One part of a thing.
#[derive(Clone)]
pub struct Part {
    pub heard_on: Option<String>,
    pub template: Option<Template>,
    pub told_on: Option<String>,
    pub command_template: Option<Template>,
    /// Whether the home assumes that the device did what it was told.
    pub is_assumed: bool,
}

impl Part {
    /// Read a part by the names of its fields: where it is heard, how that is
    /// read, where it is told and how. An empty name is a field there is none
    /// of.
    pub fn read(
        fields: Fields<'_>,
        [heard_on, template, told_on, command_template]: [&'static str; 4],
    ) -> Result<Self, Problem> {
        let heard_on = fields.heard_on(heard_on)?;
        Ok(Self {
            is_assumed: fields.is("optimistic", false)? || heard_on.is_none(),
            heard_on,
            template: fields.template(template)?,
            told_on: fields.told_on(told_on)?,
            command_template: fields.template(command_template)?,
        })
    }

    pub fn read_all<const N: usize>(
        fields: Fields<'_>,
        names: [[&'static str; 4]; N],
    ) -> Result<[Self; N], Problem> {
        let parts = names.map(|names| Self::read(fields, names));
        let parts: Vec<Self> = parts.into_iter().collect::<Result<_, _>>()?;
        parts.try_into().map_err(|_| Problem::NotReadable)
    }

    /// What it has said, `None` if there is nothing in it.
    pub fn heard(&self, said: &Said<'_>, around: &Around<'_>) -> Option<String> {
        heard(self.template.as_ref(), said, around).filter(|text| !text.is_empty())
    }

    /// The message that tells it `value`.
    pub fn tell(&self, value: impl Into<Value>, around: &Around<'_>) -> Result<Told, AskError> {
        let topic = self.told_on.clone().ok_or(AskError::NotSupported)?;
        let payload = worded(self.command_template.as_ref(), value, around, [])?;
        Ok((topic, payload))
    }
}

/// The topics of `parts`, each with the number of its part.
pub fn topics(parts: &[Part]) -> Vec<(&str, u8)> {
    let parts = (0_u8..).zip(parts);
    parts
        .filter_map(|(number, part)| Some((part.heard_on.as_deref()?, number)))
        .collect()
}

/// The words for on and off.
#[derive(Clone)]
pub struct OnOff {
    pub on: String,
    pub off: String,
}

impl OnOff {
    pub fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        Ok(Self {
            on: fields.text_or("payload_on", "ON")?,
            off: fields.text_or("payload_off", "OFF")?,
        })
    }

    pub fn word(&self, is_on: bool) -> &str {
        if is_on { &self.on } else { &self.off }
    }

    /// Take in what `text` says: on, off, or that nobody knows. `None` if it
    /// is another word.
    pub fn hear(&self, text: &str, is_on: &mut Option<bool>) -> Option<()> {
        *is_on = if text == self.on {
            Some(true)
        } else if text == self.off {
            Some(false)
        } else if text == super::NOTHING {
            None
        } else {
            return None;
        };
        Some(())
    }
}

/// A device that is switched on and off by itself, next to its mode.
#[derive(Clone)]
pub struct Power {
    told_on: String,
    template: Option<Template>,
    words: OnOff,
}

impl Power {
    pub fn read(fields: Fields<'_>) -> Result<Option<Self>, Problem> {
        let Some(told_on) = fields.told_on("power_command_topic")? else {
            return Ok(None);
        };
        Ok(Some(Self {
            told_on,
            template: fields.template("power_command_template")?,
            words: OnOff::read(fields)?,
        }))
    }

    pub fn tell(&self, is_on: bool, around: &Around<'_>) -> Result<Told, AskError> {
        let payload = worded(self.template.as_ref(), self.words.word(is_on), around, [])?;
        Ok((self.told_on.clone(), payload))
    }
}

/// A scale of a device: which of its numbers is nothing and which is all.
#[derive(Clone, Copy)]
pub struct Scale {
    pub closed: i32,
    pub open: i32,
}

impl Scale {
    /// How many numbers there are, or `None` if there is no scale.
    pub fn length(self) -> Option<f64> {
        let length = f64::from(self.open) - f64::from(self.closed);
        (length != 0.0).then_some(length)
    }

    /// `value` in percent (`ranged_value_to_percentage`).
    pub fn percent(self, value: f64) -> Option<f64> {
        let share = (value - f64::from(self.closed)) * 100.0 / self.length()?;
        Some(share.floor())
    }

    /// The number of the device for `percent`, with what is behind the point
    /// (`percentage_to_ranged_value`).
    pub fn value(self, percent: u8) -> f64 {
        let length = self.length().unwrap_or(0.0);
        f64::from(percent) * length / 100.0 + f64::from(self.closed)
    }
}

/// The unit of the home.
pub const CELSIUS: &str = "°C";

/// How a device counts degrees. The home counts in Celsius.
#[derive(Clone, Copy)]
pub struct Degrees {
    is_in_fahrenheit: bool,
    precision: f64,
}

impl Degrees {
    pub fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let is_in_fahrenheit = match fields.text("temperature_unit")?.as_deref() {
            None | Some("C" | "c") => false,
            Some("F" | "f") => true,
            Some(_) => return Err(Problem::Value("temperature_unit")),
        };
        let precision = fields.number("precision")?.unwrap_or(0.1);
        if ![0.1, 0.5, 1.0].contains(&precision) {
            return Err(Problem::Value("precision"));
        }
        Ok(Self {
            is_in_fahrenheit,
            precision,
        })
    }

    /// `celsius` as the device counts.
    pub fn of_the_device(self, celsius: f64) -> f64 {
        if self.is_in_fahrenheit {
            let scaled = celsius * 1.8;
            scaled + 32.0
        } else {
            celsius
        }
    }

    /// `degrees` of the device as the home shows them.
    pub fn shown(self, degrees: f64) -> Json {
        let celsius = if self.is_in_fahrenheit {
            (degrees - 32.0) / 1.8
        } else {
            degrees
        };
        let shown = if self.precision >= 1.0 {
            celsius.round_ties_even()
        } else if self.precision >= 0.5 {
            (celsius * 2.0).round_ties_even() / 2.0
        } else {
            text::rounded(celsius, 1)
        };
        json!(shown)
    }
}

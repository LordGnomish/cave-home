// SPDX-License-Identifier: Apache-2.0
//! A number that can be set (`components/mqtt/number.py`).

use super::{Around, Kind, Look, Told, heard, is_assumed, worded};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use crate::{classes, text};
use minijinja::Value;

#[derive(Clone)]
pub struct Number {
    class: Option<&'static str>,
    unit: Option<String>,
    mode: &'static str,
    least: f64,
    most: f64,
    step: f64,
    command_topic: String,
    command_template: Option<Template>,
    state_topic: Option<String>,
    template: Option<Template>,
    /// What the device says for a number it does not know.
    reset: String,
    is_assumed: bool,
    value: Option<String>,
}

impl Kind for Number {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["max", "min", "step"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let class = fields.one_of("device_class", &classes::SENSOR)?;
        if class.is_some_and(|class| classes::NOT_NUMBERS.contains(&class)) {
            return Err(Problem::Value("device_class"));
        }
        let least = fields.number("min")?.unwrap_or(0.0);
        let most = fields.number("max")?.unwrap_or(100.0);
        if least > most {
            return Err(Problem::NotTogether("min", "max"));
        }
        let step = fields.number("step")?.unwrap_or(1.0);
        if step < 0.001 {
            return Err(Problem::Value("step"));
        }
        let mode = match fields.text("mode")?.as_deref() {
            None | Some("auto") => "auto",
            Some("box") => "box",
            Some("slider") => "slider",
            Some(_) => return Err(Problem::Value("mode")),
        };
        let state_topic = fields.heard_on("state_topic")?;
        let unit = fields.text_or_null("unit_of_measurement")?;
        Ok(Self {
            class,
            unit: unit.map(|unit| classes::unit(&unit).to_owned()),
            mode,
            least,
            most,
            step,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template: fields.template("command_template")?,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            template: fields.template("value_template")?,
            reset: fields.text_or("payload_reset", "None")?,
            value: None,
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
        if text == self.reset {
            self.value = None;
            return Some(());
        }
        let number = text::read_float(&text).filter(|number| self.has(*number))?;
        // One that is written with digits alone is a whole number.
        let is_whole = text.bytes().all(|byte| byte.is_ascii_digit());
        let whole = text::read_whole(&text).filter(|_| is_whole);
        self.value = Some(whole.map_or_else(|| text::float(number), |whole| whole.to_string()));
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.value.clone())
            .with("min", self.least)
            .with("max", self.most)
            .with("step", self.step)
            .with("mode", self.mode)
            .with_some("device_class", self.class)
            .with_some("unit_of_measurement", self.unit.clone())
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Value(number) = *wish else {
            return Err(AskError::NotSupported);
        };
        if !self.has(number) {
            return Err(AskError::Value);
        }
        let whole = text::whole(number);
        let value = whole
            .filter(|_| number.fract() == 0.0)
            .map_or_else(|| Value::from(number), Value::from);
        let shown = text::value(&value);
        let payload = worded(self.command_template.as_ref(), value, around, [])?;
        if self.is_assumed {
            self.value = Some(shown);
        }
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.value.clone_from(&before.value);
    }
}

impl Number {
    fn has(&self, number: f64) -> bool {
        (self.least..=self.most).contains(&number)
    }
}

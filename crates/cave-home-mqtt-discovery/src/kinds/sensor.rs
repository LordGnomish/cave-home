// SPDX-License-Identifier: Apache-2.0
//! A sensor: a temperature, a meter, a word (`components/mqtt/sensor.py`,
//! `components/sensor/__init__.py`).

use super::binary_sensor::Silence;
use super::{Around, Kind, Look, NOTHING, heard, heard_if_there};
use crate::fields::{Fields, Problem, needed};
use crate::moments::{self, Digits};
use crate::template::{Said, Template};
use crate::{classes, text};
use serde_json::Value;
use std::time::Instant;

/// The longest state a home has, in characters.
const LONGEST: usize = 255;

#[derive(Clone)]
pub struct Sensor {
    class: Option<&'static str>,
    state_class: Option<&'static str>,
    unit: Option<String>,
    options: Option<Vec<Value>>,
    /// Whether everything it says has to be a number.
    is_number: bool,
    state_topic: String,
    template: Option<Template>,
    reset_template: Option<Template>,
    value: Option<String>,
    last_reset: Option<String>,
    silence: Silence,
}

impl Kind for Sensor {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["last_reset", "state_class"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let class = fields.one_of("device_class", &classes::SENSOR)?;
        let state_class = fields.one_of("state_class", &classes::STATE_CLASSES)?;
        let unit = fields
            .text_or_null("unit_of_measurement")?
            .filter(|unit| !unit.trim().is_empty())
            .map(|unit| classes::unit(&unit).to_owned());
        let precision = fields.count("suggested_display_precision", 0)?;
        let options = fields.list("options");
        if let Some(options) = &options {
            if options.is_empty() {
                return Err(Problem::Value("options"));
            }
            if state_class.is_some() {
                return Err(Problem::NotTogether("options", "state_class"));
            }
            if unit.is_some() {
                return Err(Problem::NotTogether("options", "unit_of_measurement"));
            }
            if class != Some("enum") {
                return Err(Problem::NotTogether("options", "device_class"));
            }
        }
        let reset_template = fields.template("last_reset_value_template")?;
        if reset_template.is_some() && state_class != Some("total") {
            return Err(Problem::NotTogether(
                "last_reset_value_template",
                "state_class",
            ));
        }
        if state_class == Some("measurement_angle") && unit.as_deref() != Some(classes::ANGLE) {
            return Err(Problem::NotTogether("unit_of_measurement", "state_class"));
        }
        let units = class.and_then(classes::units).filter(|_| unit.is_some());
        if units.is_some_and(|units| !units.contains(&unit.as_deref())) {
            return Err(Problem::NotTogether("unit_of_measurement", "device_class"));
        }
        let is_no_number = class.is_some_and(|class| classes::NOT_NUMBERS.contains(&class));
        if is_no_number && unit.is_some() {
            // Such a sensor would never have a state.
            return Err(Problem::NotTogether("unit_of_measurement", "device_class"));
        }
        let is_measured = state_class.is_some() || unit.is_some() || precision.is_some();
        Ok(Self {
            is_number: !is_no_number && (is_measured || class.is_some()),
            class,
            state_class,
            unit,
            options: options.map(|options| options.into_iter().cloned().collect()),
            state_topic: needed("state_topic", fields.heard_on("state_topic")?)?,
            template: fields.template("value_template")?,
            reset_template,
            value: None,
            last_reset: None,
            silence: Silence::read(fields)?,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        vec![(&self.state_topic, 0)]
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        self.silence.end(around.now);
        if let Some(text) = heard_if_there(self.template.as_ref(), said, around) {
            self.hear_value(text);
        }
        if let Some(template) = &self.reset_template {
            let reset = heard(Some(template), said, around)
                .as_deref()
                .and_then(moments::read);
            if let Some(reset) = reset {
                self.last_reset = Some(moments::write(reset.at, reset.offset, Digits::AsNeeded));
            }
        }
        // It is there, whatever it says.
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.value.clone())
            .with_some("device_class", self.class)
            .with_some("state_class", self.state_class)
            .with_some("unit_of_measurement", self.unit.clone())
            .with_some("options", self.options.clone())
            .with_some("last_reset", self.last_reset.clone())
    }

    fn next_moment(&self) -> Option<Instant> {
        self.silence.next_moment()
    }

    fn pass(&mut self, now: Instant) {
        self.silence.pass(now);
    }

    fn is_silent(&self) -> bool {
        self.silence.is_too_long()
    }

    fn take_over(&mut self, before: &Self) {
        self.value.clone_from(&before.value);
        self.last_reset.clone_from(&before.last_reset);
    }
}

impl Sensor {
    fn hear_value(&mut self, text: String) {
        if text == NOTHING {
            self.value = None;
        } else if self.is_number {
            let is_number = text::read_float(&text).is_some_and(f64::is_finite);
            if is_number && text.len() <= LONGEST {
                self.value = Some(text);
            }
        } else if matches!(self.class, Some("timestamp" | "uptime" | "date")) {
            self.hear_moment(&text);
        } else if self
            .options
            .as_ref()
            .is_none_or(|options| options.iter().any(|option| option.as_str() == Some(&*text)))
        {
            self.value = (text.chars().count() <= LONGEST).then_some(text);
        }
    }

    fn hear_moment(&mut self, text: &str) {
        let Some(moment) = moments::read(text) else {
            self.value = None;
            return;
        };
        if self.class == Some("date") {
            let day = moments::write(moment.at, None, Digits::None);
            self.value = day.split('T').next().map(str::to_owned);
        } else if let Some(offset) = moment.offset {
            // Without one nobody knows when it is.
            let at = moment.at.assume_offset(offset);
            self.value = Some(moments::write_utc(at, Digits::None));
        }
    }
}

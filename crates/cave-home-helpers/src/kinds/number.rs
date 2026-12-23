// SPDX-License-Identifier: Apache-2.0
//! `input_number`: a number between two limits, with a slider or a box.

use super::{
    Data, Done, Form, Helper, Kind, Saved, Service, attributes, data, needed, nothing, only,
};
use crate::value::{self, python, real};
use crate::when::Now;
use serde_json::{Value, json};

pub const KIND: Kind = Kind {
    domain: "input_number",
    form: Form::Named {
        article: "an",
        settings: &[
            "min",
            "max",
            "initial",
            "step",
            "unit_of_measurement",
            "mode",
        ],
        read: |block, found| {
            let before = found.problems.len();
            block.needs("min", found);
            block.needs("max", found);
            let (min, max) = (block.number("min", found), block.number("max", found));
            let initial = block.number("initial", found);
            let step = block.read("step", "a number above 0", found, |value| {
                value::number(value).filter(|step| *step >= 1e-9)
            });
            let unit = block.text("unit_of_measurement", found);
            let mode = block.one_of("mode", &["slider", "box"], found);
            let line = |name| block.get(name).map_or(block.line, |(line, _)| line);
            if let (Some(min), Some(max)) = (min, max) {
                if min >= max {
                    found.tell(
                        line("max"),
                        format!("`max` has to be more than `min`, which is {min}"),
                    );
                } else if initial.is_some_and(|initial| !(min..=max).contains(&initial)) {
                    let what = format!("`initial` has to be from {min} to {max}");
                    found.tell(line("initial"), what);
                }
            }
            if found.problems.len() > before {
                return None;
            }
            Some(super::Settings::Number(Settings {
                min: min?,
                max: max?,
                initial,
                step: step.unwrap_or(1.0),
                unit,
                mode: mode.unwrap_or("slider"),
            }))
        },
    },
    services: &[
        Service {
            name: "set_value",
            check: |given| {
                only(given, &["value"])?;
                let value = needed(given, "value", "a number", value::number)?;
                Ok(data([("value", real(value))]))
            },
            answers: false,
        },
        Service {
            name: "increment",
            check: nothing,
            answers: false,
        },
        Service {
            name: "decrement",
            check: nothing,
            answers: false,
        },
    ],
};

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    min: f64,
    max: f64,
    /// What it is after every start; without it, what it was before.
    initial: Option<f64>,
    step: f64,
    unit: Option<String>,
    mode: &'static str,
}

pub struct Number {
    settings: Settings,
    value: f64,
}

impl Number {
    pub fn new(settings: Settings) -> Self {
        Self {
            value: settings.initial.unwrap_or(settings.min),
            settings,
        }
    }
}

impl Helper for Number {
    fn shown(&self) -> Saved {
        let settings = &self.settings;
        let mut attributes = attributes([
            ("initial", settings.initial.map_or(Value::Null, real)),
            ("min", real(settings.min)),
            ("max", real(settings.max)),
            ("step", real(settings.step)),
            ("mode", json!(settings.mode)),
        ]);
        if let Some(unit) = &settings.unit {
            attributes.insert("unit_of_measurement".to_owned(), json!(unit));
        }
        Saved {
            state: python(self.value),
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        let saved = saved.filter(|_| self.settings.initial.is_none());
        let value = saved.and_then(|saved| saved.state.parse::<f64>().ok());
        let is_within = |value: &f64| (self.settings.min..=self.settings.max).contains(value);
        if let Some(value) = value.filter(is_within) {
            self.value = value;
        }
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Number(settings) = settings {
            self.settings = settings.clone();
        }
        self.value = self.value.min(self.settings.max).max(self.settings.min);
        Done::written()
    }

    fn serve(&mut self, service: &str, data: &Data, _now: &Now) -> Result<Done, String> {
        let Settings { min, max, step, .. } = self.settings;
        let value = match service {
            "increment" => (self.value + step).min(max),
            "decrement" => (self.value - step).max(min),
            _ => data.get("value").and_then(value::number).unwrap_or(min),
        };
        if !(min..=max).contains(&value) {
            return Err(format!("{value} is not between {min} and {max}"));
        }
        self.value = value;
        Ok(Done::written())
    }
}

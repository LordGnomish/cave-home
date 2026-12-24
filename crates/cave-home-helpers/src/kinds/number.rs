// SPDX-License-Identifier: Apache-2.0
//! `input_number`: a number between two limits, with a slider or a box.
//!
//! It has the unit that stands in the file. A temperature in degrees Fahrenheit is
//! shown in degrees Celsius, as everything in the home, and is given in them.

use super::{Data, Done, Form, Helper, Kind, Saved, attributes, data, needed, service};
use crate::value::{self, python, real};
use crate::when::Now;
use cave_home_hub::units::{Units, is_known, shown_in, written};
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
            "device_class",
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
            let what = "a kind of number, such as `temperature`";
            let device_class = block.read("device_class", what, found, |value| {
                let class = value::text(value)?.to_lowercase();
                let is_number = is_known(&class) && !NO_NUMBERS.contains(&class.as_str());
                is_number.then_some(class)
            });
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
            if let Some(class) = &device_class {
                let units = Units::of(class);
                if units.is_some_and(|units| !units.has(unit.as_deref().unwrap_or_default())) {
                    let what = "`unit_of_measurement` has to be one that goes with the \
                                `device_class`";
                    found.tell(line("unit_of_measurement"), format!("{what} `{class}`"));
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
                device_class,
                mode: mode.unwrap_or("slider"),
            }))
        },
    },
    services: &[
        service!("set_value", ["value"], |given| {
            let value = needed(given, "value", "a number", value::number)?;
            Ok(data([("value", real(value))]))
        }),
        service!("increment"),
        service!("decrement"),
    ],
};

/// The kinds of sensors that say something else than a number.
const NO_NUMBERS: [&str; 4] = ["date", "enum", "timestamp", "uptime"];

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    min: f64,
    max: f64,
    /// What it is after every start; without it, what it was before.
    initial: Option<f64>,
    step: f64,
    unit: Option<String>,
    device_class: Option<String>,
    mode: &'static str,
}

impl Settings {
    /// The units, that of the file, and the one in which the home shows it instead.
    fn other_unit(&self) -> Option<(Units, &str, &'static str)> {
        let (class, unit) = (self.device_class.as_deref()?, self.unit.as_deref()?);
        Some((Units::of(class)?, unit, shown_in(Some(class), unit)?))
    }

    /// `value`, which is in the unit of the file, as the home shows it: `rounded`
    /// to as many places as it has there.
    fn shown(&self, value: f64, rounded: impl Fn(f64, usize) -> f64) -> f64 {
        let shown = self.other_unit().and_then(|(units, from, to)| {
            let shown = units.convert(value, from, to)?;
            let text = python(value);
            let places = text.split_once('.').map_or(0, |(_, places)| places.len());
            Some(rounded(shown, places))
        });
        shown.unwrap_or(value)
    }

    /// `shown`, which somebody has given in the unit of the home, in that of the
    /// file. What was rounded there does not go beyond the limits here.
    fn given(&self, shown: f64) -> f64 {
        let unit = self.other_unit();
        let value = unit.and_then(|(units, from, to)| units.convert(shown, to, from));
        value.unwrap_or(shown).max(self.min).min(self.max)
    }

    /// The limits as the home shows them, with everything between them.
    fn limits(&self) -> (f64, f64) {
        let scale = |places| 10_f64.powi(i32::try_from(places).unwrap_or(i32::MAX));
        let below = |number: f64, places: usize| (number * scale(places)).floor() / scale(places);
        let above = |number: f64, places: usize| (number * scale(places)).ceil() / scale(places);
        (self.shown(self.min, below), self.shown(self.max, above))
    }
}

/// `number` with so many places behind the point, as Python rounds it.
fn nearest(number: f64, places: usize) -> f64 {
    format!("{number:.places$}").parse().unwrap_or(number)
}

pub struct Number {
    settings: Settings,
    /// In the unit of the file.
    value: f64,
    /// What it has begun with. It stays that when the file is read again.
    initial: Option<f64>,
}

impl Number {
    pub fn new(settings: Settings) -> Self {
        Self {
            value: settings.initial.unwrap_or(settings.min),
            initial: settings.initial,
            settings,
        }
    }
}

impl Helper for Number {
    fn shown(&self) -> Saved {
        let settings = &self.settings;
        let (min, max) = settings.limits();
        let mut attributes = attributes([
            ("initial", self.initial.map_or(Value::Null, real)),
            ("min", real(min)),
            ("max", real(max)),
            ("step", real(settings.step)),
            ("mode", json!(settings.mode)),
        ]);
        let mut add = |name: &str, value| attributes.insert(name.to_owned(), value);
        let shown_unit = settings.other_unit().map(|(_, _, to)| to);
        if let Some(unit) = shown_unit.or(settings.unit.as_deref()) {
            add("unit_of_measurement", json!(unit));
        }
        if let Some(class) = &settings.device_class {
            add("device_class", json!(class));
        }
        Saved {
            state: written(settings.shown(self.value, nearest)),
            attributes,
        }
    }

    /// The number in the unit of the file, with all of its digits.
    fn kept(&self) -> Saved {
        Saved {
            state: python(self.value),
            ..self.shown()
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
        self.value = match service {
            "increment" => (self.value + step).min(max),
            "decrement" => (self.value - step).max(min),
            _ => {
                let (min, max) = self.settings.limits();
                let value = data.get("value").and_then(value::number).unwrap_or(min);
                if !(min..=max).contains(&value) {
                    return Err(format!("{value} is not between {min} and {max}"));
                }
                self.settings.given(value)
            }
        };
        Ok(Done::written())
    }
}

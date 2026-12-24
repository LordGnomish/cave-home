// SPDX-License-Identifier: Apache-2.0
//! A device that heats water (`components/mqtt/water_heater.py`,
//! `components/water_heater/__init__.py`).

use super::part::{self, CELSIUS, Degrees, Part, Power};
use super::{Around, Kind, Look, NOTHING, Told};
use crate::fields::{Fields, Problem};
use crate::template::Said;
use crate::text;
use crate::wish::{AskError, Wish};
use cave_home_hub::command::WaterHeater as WaterHeaterWish;
use cave_home_hub::feature::water_heater::{ON_OFF, OPERATION_MODE, TARGET_TEMPERATURE};
use serde_json::{Value as Json, json};

/// The numbers of the parts, in the order in which they are heard.
const MODE: usize = 0;
const CURRENT: usize = 1;
const TARGET: usize = 2;

const NAMES: [[&str; 4]; 3] = [
    [
        "mode_state_topic",
        "mode_state_template",
        "mode_command_topic",
        "mode_command_template",
    ],
    [
        "current_temperature_topic",
        "current_temperature_template",
        "",
        "",
    ],
    [
        "temperature_state_topic",
        "temperature_state_template",
        "temperature_command_topic",
        "temperature_command_template",
    ],
];

/// The modes of a device that does not say which it has.
const USUAL_MODES: [&str; 7] = [
    "eco",
    "electric",
    "gas",
    "heat_pump",
    "high_demand",
    "performance",
    "off",
];

/// The limits of a device that does not say any: 110 and 140 degrees
/// Fahrenheit, in Celsius.
const LEAST: f64 = 78.0 / 1.8;
const MOST: f64 = 60.0;

#[derive(Clone)]
pub struct WaterHeater {
    parts: [Part; 3],
    power: Option<Power>,
    degrees: Degrees,
    modes: Vec<String>,
    /// These four are in the unit of the device.
    least: f64,
    most: f64,
    current: Option<f64>,
    target: Option<f64>,
    mode: Option<String>,
}

impl Kind for WaterHeater {
    const OWN_ATTRIBUTES: &'static [&'static str] = &[
        "current_temperature",
        "max_temp",
        "min_temp",
        "operation_list",
        "operation_mode",
        "temperature",
    ];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        // The template for every part that has none of its own.
        let all = fields.template("value_template")?;
        let mut parts = Part::read_all(fields, NAMES)?;
        for part in &mut parts {
            if part.template.is_none() {
                part.template.clone_from(&all);
            }
        }
        let degrees = Degrees::read(fields)?;
        let or = |name, usual: f64| {
            let given = fields.number(name)?;
            Ok(given.unwrap_or_else(|| degrees.of_the_device(usual)))
        };
        let start = or("initial", LEAST)?;
        let modes = fields.texts("modes")?;
        Ok(Self {
            power: Power::read(fields)?,
            degrees,
            modes: modes.unwrap_or_else(|| USUAL_MODES.map(str::to_owned).to_vec()),
            least: or("min_temp", LEAST)?,
            most: or("max_temp", MOST)?,
            current: None,
            target: parts[TARGET].is_assumed.then_some(start),
            mode: parts[MODE].is_assumed.then(|| "off".to_owned()),
            parts,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        part::topics(&self.parts)
    }

    fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let part = usize::from(part);
        let text = self.parts.get(part)?.heard(said, around)?;
        if part == MODE {
            if text != NOTHING && !self.modes.contains(&text) {
                return None;
            }
            self.mode = Some(text).filter(|mode| mode != NOTHING);
            return Some(());
        }
        let degrees = if text == NOTHING {
            None
        } else {
            let degrees = text::read_float(&text);
            Some(degrees.filter(|degrees| degrees.is_finite())?)
        };
        if part == CURRENT {
            self.current = degrees;
        } else {
            self.target = degrees;
        }
        Some(())
    }

    fn look(&self) -> Look {
        let is_there =
            |part: usize| self.parts[part].heard_on.is_some() || self.parts[part].told_on.is_some();
        let features = [
            (is_there(TARGET), TARGET_TEMPERATURE),
            (is_there(MODE), OPERATION_MODE),
            (self.power.is_some(), ON_OFF),
        ]
        .into_iter()
        .filter(|(is_there, _)| *is_there)
        .fold(0, |features, (_, feature)| features | feature);
        let shown = |value: Option<f64>| json!(value.map(|value| self.degrees.shown(value)));
        let look = Look::new(self.mode.clone())
            .with("min_temp", self.degrees.shown(self.least))
            .with("max_temp", self.degrees.shown(self.most))
            .with("current_temperature", shown(self.current))
            .with("temperature", shown(self.target))
            .with("target_temp_high", Json::Null)
            .with("target_temp_low", Json::Null)
            .with("temperature_unit", CELSIUS)
            .with("supported_features", features);
        if !is_there(MODE) {
            return look;
        }
        look.with("operation_list", self.modes.clone())
            .with("operation_mode", self.mode.clone())
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::WaterHeater(wish) = wish else {
            return Err(AskError::NotSupported);
        };
        Ok(match wish {
            WaterHeaterWish::On | WaterHeaterWish::Off => {
                let power = self.power.as_ref().ok_or(AskError::NotSupported)?;
                vec![power.tell(*wish == WaterHeaterWish::On, around)?]
            }
            WaterHeaterWish::Mode(mode) => vec![self.set_mode(mode, around)?],
            WaterHeaterWish::Temperature { to, mode } => {
                let mode = mode.as_ref().map(|mode| self.set_mode(mode, around));
                let mode = mode.transpose()?;
                let degrees = self.degrees.of_the_device(*to);
                let told = self.parts[TARGET].tell(degrees, around)?;
                if self.parts[TARGET].is_assumed {
                    self.target = Some(degrees);
                }
                mode.into_iter().chain([told]).collect()
            }
            // No announcement has that.
            WaterHeaterWish::Away(_) => return Err(AskError::NotSupported),
        })
    }

    fn take_over(&mut self, before: &Self) {
        self.current = before.current;
        self.target = before.target.or(self.target);
        let mode = before.mode.as_ref();
        let mode = mode.filter(|mode| self.modes.contains(mode));
        self.mode = mode.cloned().or_else(|| self.mode.take());
    }
}

impl WaterHeater {
    fn set_mode(&mut self, mode: &str, around: &Around<'_>) -> Result<Told, AskError> {
        if !self.modes.iter().any(|known| known == mode) {
            return Err(AskError::Value);
        }
        let told = self.parts[MODE].tell(mode, around)?;
        if self.parts[MODE].is_assumed {
            self.mode = Some(mode.to_owned());
        }
        Ok(told)
    }
}

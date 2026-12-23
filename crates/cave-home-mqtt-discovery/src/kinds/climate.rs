// SPDX-License-Identifier: Apache-2.0
//! A heating or an air conditioner (`components/mqtt/climate.py`,
//! `components/climate/__init__.py`).
//!
//! The home counts in degrees Celsius. A device that counts in Fahrenheit is
//! told and heard in Fahrenheit.

use super::{Around, Kind, Look, NOTHING, Told, heard, worded};
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template};
use crate::text;
use crate::wish::{AskError, Wish};
use minijinja::Value;
use serde_json::{Value as Json, json};
use std::array;

/// What it can be asked for.
const TARGET: u32 = 1;
const RANGE: u32 = 2;
const HUMIDITY: u32 = 4;
const FAN: u32 = 8;
const PRESET: u32 = 16;
const SWING: u32 = 32;
const ON_AND_OFF: u32 = 128 + 256;
const SWING_HORIZONTAL: u32 = 512;

/// What a heating can do, in the words of Home Assistant (`HVACMode`).
const MODES: [&str; 7] = [
    "off",
    "heat",
    "cool",
    "heat_cool",
    "auto",
    "dry",
    "fan_only",
];
/// What it does at the moment (`HVACAction`).
const ACTIONS: [&str; 8] = [
    "cooling",
    "defrosting",
    "drying",
    "fan",
    "heating",
    "idle",
    "off",
    "preheating",
];
/// The name for no preset.
const NO_PRESET: &str = "none";

/// The numbers of the parts, in the order in which they are heard.
const ACTION: usize = 0;
const CURRENT_HUMIDITY: usize = 1;
const TARGET_HUMIDITY: usize = 2;
const MODE: usize = 3;
const FAN_MODE: usize = 4;
const SWING_HORIZONTAL_MODE: usize = 5;
const SWING_MODE: usize = 6;
const PRESET_MODE: usize = 7;
const CURRENT_TEMPERATURE: usize = 8;
const TEMPERATURE: usize = 9;
const LOW: usize = 10;
const HIGH: usize = 11;
const PARTS: usize = 12;

/// The names of the fields for each part: where it is heard, how it is read,
/// where it is told and how. An empty name is a field there is none of.
const NAMES: [[&str; 4]; PARTS] = [
    ["action_topic", "action_template", "", ""],
    [
        "current_humidity_topic",
        "current_humidity_template",
        "",
        "",
    ],
    [
        "target_humidity_state_topic",
        "target_humidity_state_template",
        "target_humidity_command_topic",
        "target_humidity_command_template",
    ],
    [
        "mode_state_topic",
        "mode_state_template",
        "mode_command_topic",
        "mode_command_template",
    ],
    [
        "fan_mode_state_topic",
        "fan_mode_state_template",
        "fan_mode_command_topic",
        "fan_mode_command_template",
    ],
    [
        "swing_horizontal_mode_state_topic",
        "swing_horizontal_mode_state_template",
        "swing_horizontal_mode_command_topic",
        "swing_horizontal_mode_command_template",
    ],
    [
        "swing_mode_state_topic",
        "swing_mode_state_template",
        "swing_mode_command_topic",
        "swing_mode_command_template",
    ],
    [
        "preset_mode_state_topic",
        "preset_mode_value_template",
        "preset_mode_command_topic",
        "preset_mode_command_template",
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
    [
        "temperature_low_state_topic",
        "temperature_low_state_template",
        "temperature_low_command_topic",
        "temperature_low_command_template",
    ],
    [
        "temperature_high_state_topic",
        "temperature_high_state_template",
        "temperature_high_command_topic",
        "temperature_high_command_template",
    ],
];

/// One part of a heating, with its topics and templates.
#[derive(Clone)]
struct Part {
    heard_on: Option<String>,
    template: Option<Template>,
    told_on: Option<String>,
    command_template: Option<Template>,
    /// Whether the home assumes that the device did what it was told.
    is_assumed: bool,
}

/// What a part says.
#[derive(Clone, Default)]
enum Heard {
    #[default]
    Nothing,
    Number(f64),
    Word(String),
}

#[derive(Clone)]
pub struct Climate {
    parts: [Part; PARTS],
    /// What each part has said last. Of the parts, only the names in
    /// [`NAMES`] say whether it is a number or a word.
    says: [Heard; PARTS],
    is_assumed: bool,
    is_in_fahrenheit: bool,
    modes: Vec<String>,
    presets: Vec<String>,
    fan_modes: Vec<String>,
    swing_modes: Vec<String>,
    swing_horizontal_modes: Vec<String>,
    /// In the unit of the device.
    least: f64,
    most: f64,
    step: f64,
    precision: f64,
    least_humidity: f64,
    most_humidity: f64,
    power: Option<Power>,
    features: u32,
}

/// A device that is switched on and off by itself, next to its mode.
#[derive(Clone)]
struct Power {
    told_on: String,
    template: Option<Template>,
    on: String,
    off: String,
}

impl Kind for Climate {
    const OWN_ATTRIBUTES: &'static [&'static str] = &[
        "current_humidity",
        "current_temperature",
        "fan_mode",
        "fan_modes",
        "humidity",
        "hvac_action",
        "hvac_modes",
        "max_humidity",
        "max_temp",
        "min_humidity",
        "min_temp",
        "preset_mode",
        "preset_modes",
        "swing_horizontal_mode",
        "swing_horizontal_modes",
        "swing_mode",
        "swing_modes",
        "target_temp_high",
        "target_temp_low",
        "target_temp_step",
        "temperature",
    ];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let parts = Part::read_all(fields)?;
        let words = |name, default: &[&str]| {
            let given = fields.texts(name)?;
            Ok(given.unwrap_or_else(|| default.iter().map(|word| (*word).to_owned()).collect()))
        };
        let has_presets = fields.has("preset_modes");
        if has_presets != parts[PRESET_MODE].told_on.is_some() {
            return Err(Problem::NotTogether(
                "preset_mode_command_topic",
                "preset_modes",
            ));
        }
        let mut presets: Vec<String> = words("preset_modes", &[])?;
        if presets.iter().any(|preset| preset == NO_PRESET) {
            return Err(Problem::Value("preset_modes"));
        }
        if !presets.is_empty() {
            presets.insert(0, NO_PRESET.to_owned());
        }
        let least_humidity = fields.number("min_humidity")?.unwrap_or(30.0);
        let most_humidity = fields.number("max_humidity")?.unwrap_or(99.0);
        if least_humidity < 0.0 || least_humidity >= most_humidity || most_humidity > 100.0 {
            return Err(Problem::NotTogether("min_humidity", "max_humidity"));
        }
        if parts[TARGET_HUMIDITY].heard_on.is_some() && parts[TARGET_HUMIDITY].told_on.is_none() {
            return Err(Problem::Missing("target_humidity_command_topic"));
        }
        let is_in_fahrenheit = match fields.text("temperature_unit")?.as_deref() {
            None | Some("C" | "c") => false,
            Some("F" | "f") => true,
            Some(_) => return Err(Problem::Value("temperature_unit")),
        };
        let own = |celsius: f64| {
            if is_in_fahrenheit {
                to_fahrenheit(celsius)
            } else {
                celsius
            }
        };
        let precision = fields.number("precision")?;
        if precision.is_some_and(|precision| ![0.1, 0.5, 1.0].contains(&precision)) {
            return Err(Problem::Value("precision"));
        }
        let power = fields
            .told_on("power_command_topic")?
            .map(|told_on| {
                Ok(Power {
                    told_on,
                    template: fields.template("power_command_template")?,
                    on: fields.text_or("payload_on", "ON")?,
                    off: fields.text_or("payload_off", "OFF")?,
                })
            })
            .transpose()?;
        let start = fields.number("initial")?.unwrap_or_else(|| own(21.0));
        let says = array::from_fn(|part| match part {
            PRESET_MODE => Heard::Word(NO_PRESET.to_owned()),
            _ if !parts[part].is_assumed => Heard::Nothing,
            TEMPERATURE | LOW | HIGH => Heard::Number(start),
            MODE | SWING_MODE | SWING_HORIZONTAL_MODE => Heard::Word("off".to_owned()),
            FAN_MODE => Heard::Word("low".to_owned()),
            _ => Heard::Nothing,
        });
        let swings = ["on", "off"];
        Ok(Self {
            features: features(&parts),
            is_assumed: fields.is("optimistic", false)?,
            is_in_fahrenheit,
            modes: words("modes", &["auto", "off", "cool", "heat", "dry", "fan_only"])?,
            presets,
            fan_modes: words("fan_modes", &["auto", "low", "medium", "high"])?,
            swing_modes: words("swing_modes", &swings)?,
            swing_horizontal_modes: words("swing_horizontal_modes", &swings)?,
            least: fields.number("min_temp")?.unwrap_or_else(|| own(7.0)),
            most: fields.number("max_temp")?.unwrap_or_else(|| own(35.0)),
            step: fields.number("temp_step")?.unwrap_or(1.0),
            precision: precision.unwrap_or(0.1),
            least_humidity,
            most_humidity,
            power,
            parts,
            says,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        let parts = (0_u8..).zip(&self.parts);
        parts
            .filter_map(|(number, part)| Some((part.heard_on.as_deref()?, number)))
            .collect()
    }

    fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let part = usize::from(part);
        let text = heard(self.parts.get(part)?.template.as_ref(), said, around)?;
        self.says[part] = match part {
            _ if text.is_empty() => return None,
            PRESET_MODE if text == NO_PRESET => Heard::Word(text),
            PRESET_MODE if text == NOTHING => Heard::Word(NO_PRESET.to_owned()),
            _ if text == NOTHING => Heard::Nothing,
            ACTION | MODE | FAN_MODE | SWING_MODE | SWING_HORIZONTAL_MODE | PRESET_MODE => {
                if !self.knows(part, &text) {
                    return None;
                }
                Heard::Word(text)
            }
            _ => Heard::Number(text::read_float(&text).filter(|number| number.is_finite())?),
        };
        Some(())
    }

    fn look(&self) -> Look {
        let has = |feature: u32| self.features & feature != 0;
        let degrees = |part: usize| json!(self.number(part).map(|value| self.shown(value)));
        let mut look = Look::new(self.word(MODE))
            .with("hvac_modes", self.modes.clone())
            .with("min_temp", self.shown(self.least))
            .with("max_temp", self.shown(self.most))
            .with("target_temp_step", self.step)
            .with("current_temperature", degrees(CURRENT_TEMPERATURE))
            .with("supported_features", self.features)
            .with_some("current_humidity", self.number(CURRENT_HUMIDITY))
            .with_some("hvac_action", self.word(ACTION));
        if has(TARGET) {
            look = look.with("temperature", degrees(TEMPERATURE));
        }
        if has(RANGE) {
            look = look
                .with("target_temp_low", degrees(LOW))
                .with("target_temp_high", degrees(HIGH));
        }
        if has(HUMIDITY) {
            look = look
                .with("min_humidity", self.least_humidity)
                .with("max_humidity", self.most_humidity)
                .with("humidity", self.number(TARGET_HUMIDITY));
        }
        for (feature, part, one, all, list) in [
            (FAN, FAN_MODE, "fan_mode", "fan_modes", &self.fan_modes),
            (
                PRESET,
                PRESET_MODE,
                "preset_mode",
                "preset_modes",
                &self.presets,
            ),
            (
                SWING,
                SWING_MODE,
                "swing_mode",
                "swing_modes",
                &self.swing_modes,
            ),
            (
                SWING_HORIZONTAL,
                SWING_HORIZONTAL_MODE,
                "swing_horizontal_mode",
                "swing_horizontal_modes",
                &self.swing_horizontal_modes,
            ),
        ] {
            if has(feature) {
                look = look.with(one, self.word(part)).with(all, list.clone());
            }
        }
        look
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        match wish {
            Wish::TurnOn(_) => self.turn_on(around),
            Wish::TurnOff { .. } => self.turn_off(around),
            Wish::Toggle => {
                if self.word(MODE) == Some("off") {
                    self.turn_on(around)
                } else {
                    self.turn_off(around)
                }
            }
            Wish::Mode(mode) => self.choose(MODE, mode, around),
            Wish::Preset(preset) => self.choose(PRESET_MODE, preset, around),
            Wish::Fan(mode) => self.choose(FAN_MODE, mode, around),
            Wish::Swing(mode) => self.choose(SWING_MODE, mode, around),
            Wish::SwingHorizontal(mode) => self.choose(SWING_HORIZONTAL_MODE, mode, around),
            Wish::Humidity(percent) => {
                let value = f64::from(*percent);
                if !(self.least_humidity..=self.most_humidity).contains(&value) {
                    return Err(AskError::Value);
                }
                self.tell(TARGET_HUMIDITY, *percent, Heard::Number(value), around)
            }
            Wish::Temperature {
                target,
                low,
                high,
                mode,
            } => {
                let mut told = Vec::new();
                if let Some(mode) = mode {
                    told.extend(self.choose(MODE, mode, around)?);
                }
                if low.zip(*high).is_some_and(|(low, high)| low > high) {
                    return Err(AskError::Value);
                }
                for (part, degrees) in [(TEMPERATURE, target), (LOW, low), (HIGH, high)] {
                    let Some(degrees) = *degrees else {
                        continue;
                    };
                    let degrees = if self.is_in_fahrenheit {
                        to_fahrenheit(degrees)
                    } else {
                        degrees
                    };
                    if !(self.least..=self.most).contains(&degrees) {
                        return Err(AskError::Value);
                    }
                    told.extend(self.tell(part, degrees, Heard::Number(degrees), around)?);
                }
                Ok(told)
            }
            _ => Err(AskError::NotSupported),
        }
    }

    fn take_over(&mut self, before: &Self) {
        for part in 0..PARTS {
            let is_known = match &before.says[part] {
                Heard::Nothing => false,
                Heard::Number(_) => true,
                Heard::Word(word) => word == NO_PRESET || self.knows(part, word),
            };
            if is_known {
                self.says[part] = before.says[part].clone();
            }
        }
    }
}

impl Part {
    fn read_all(fields: Fields<'_>) -> Result<[Self; PARTS], Problem> {
        let is_assumed = fields.is("optimistic", false)?;
        // The template for every part that has none of its own.
        let all = fields.template("value_template")?;
        let mut parts = Vec::with_capacity(PARTS);
        for [heard_on, template, told_on, command_template] in NAMES {
            let heard_on = fields.heard_on(heard_on)?;
            parts.push(Self {
                is_assumed: is_assumed || heard_on.is_none(),
                heard_on,
                template: fields.template(template)?.or_else(|| all.clone()),
                told_on: fields.told_on(told_on)?,
                command_template: fields.template(command_template)?,
            });
        }
        parts.try_into().map_err(|_| Problem::NotReadable)
    }
}

/// What a device with these parts can be asked for.
fn features(parts: &[Part; PARTS]) -> u32 {
    let is_there = |part: usize| parts[part].heard_on.is_some() || parts[part].told_on.is_some();
    let is_told = |part: usize| parts[part].told_on.is_some();
    [
        (is_there(TEMPERATURE), TARGET),
        (is_there(LOW) || is_there(HIGH), RANGE),
        (is_told(TARGET_HUMIDITY), HUMIDITY),
        (is_there(FAN_MODE), FAN),
        (is_told(PRESET_MODE), PRESET),
        (is_there(SWING_MODE), SWING),
        (is_there(SWING_HORIZONTAL_MODE), SWING_HORIZONTAL),
    ]
    .into_iter()
    .filter(|(is_there, _)| *is_there)
    .fold(ON_AND_OFF, |features, (_, feature)| features | feature)
}

impl Climate {
    /// Whether the part `part` can say `word`.
    fn knows(&self, part: usize, word: &str) -> bool {
        let list = match part {
            ACTION => return ACTIONS.contains(&word),
            MODE if !MODES.contains(&word) => return false,
            MODE => &self.modes,
            FAN_MODE => &self.fan_modes,
            SWING_MODE => &self.swing_modes,
            SWING_HORIZONTAL_MODE => &self.swing_horizontal_modes,
            PRESET_MODE => &self.presets,
            _ => return false,
        };
        list.iter().any(|known| known == word)
    }

    const fn number(&self, part: usize) -> Option<f64> {
        match &self.says[part] {
            Heard::Number(number) => Some(*number),
            _ => None,
        }
    }

    fn word(&self, part: usize) -> Option<&str> {
        match &self.says[part] {
            Heard::Word(word) => Some(word),
            _ => None,
        }
    }

    /// `degrees` of the device as the home shows them.
    fn shown(&self, degrees: f64) -> Json {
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

    /// Tell the device `value` for the part `part`, which is then `then`
    /// unless the device says that itself.
    fn tell(
        &mut self,
        part: usize,
        value: impl Into<Value>,
        then: Heard,
        around: &Around<'_>,
    ) -> Result<Vec<Told>, AskError> {
        let parts = &self.parts[part];
        let topic = parts.told_on.clone().ok_or(AskError::NotSupported)?;
        let payload = worded(parts.command_template.as_ref(), value, around, [])?;
        if parts.is_assumed {
            self.says[part] = then;
        }
        Ok(vec![(topic, payload)])
    }

    fn choose(
        &mut self,
        part: usize,
        word: &str,
        around: &Around<'_>,
    ) -> Result<Vec<Told>, AskError> {
        if self.parts[part].told_on.is_none() {
            return Err(AskError::NotSupported);
        }
        if !self.knows(part, word) {
            return Err(AskError::Value);
        }
        self.tell(part, word, Heard::Word(word.to_owned()), around)
    }

    fn turn_on(&mut self, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        if let Some(power) = &self.power {
            let payload = worded(power.template.as_ref(), &*power.on, around, [])?;
            return Ok(vec![(power.told_on.clone(), payload)]);
        }
        let has_off = self.modes.iter().any(|mode| mode == "off");
        // The only one there is besides off, or the first of these it has.
        let only = self
            .modes
            .iter()
            .find(|mode| *mode != "off")
            .filter(|_| has_off && self.modes.len() == 2);
        let first = ["heat_cool", "heat", "cool"]
            .into_iter()
            .find_map(|known| self.modes.iter().find(|mode| *mode == known));
        let mode = only.or(first).ok_or(AskError::NotSupported)?.clone();
        self.choose(MODE, &mode, around)
    }

    fn turn_off(&mut self, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Some(power) = &self.power else {
            return self.choose(MODE, "off", around);
        };
        let payload = worded(power.template.as_ref(), &*power.off, around, [])?;
        let told = (power.told_on.clone(), payload);
        if self.is_assumed {
            self.says[MODE] = Heard::Word("off".to_owned());
        }
        Ok(vec![told])
    }
}

fn to_fahrenheit(celsius: f64) -> f64 {
    let scaled = celsius * 1.8;
    scaled + 32.0
}

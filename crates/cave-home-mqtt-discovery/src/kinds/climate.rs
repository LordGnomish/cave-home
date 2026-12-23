// SPDX-License-Identifier: Apache-2.0
//! A heating or an air conditioner (`components/mqtt/climate.py`,
//! `components/climate/__init__.py`).
//!
//! The home counts in degrees Celsius. A device that counts in Fahrenheit is
//! told and heard in Fahrenheit.

use super::part::{self, CELSIUS, Degrees, Part, Power};
use super::{Around, Kind, Look, NOTHING, Told, heard};
use crate::fields::{Fields, Problem};
use crate::template::Said;
use crate::text;
use crate::wish::{AskError, Wish};
use minijinja::Value;
use serde_json::json;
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
    degrees: Degrees,
    modes: Vec<String>,
    presets: Vec<String>,
    fan_modes: Vec<String>,
    swing_modes: Vec<String>,
    swing_horizontal_modes: Vec<String>,
    /// In the unit of the device.
    least: f64,
    most: f64,
    step: f64,
    least_humidity: f64,
    most_humidity: f64,
    power: Option<Power>,
    features: u32,
    /// Whether it wants one temperature in some modes and two in another one.
    /// It then shows the one or the two, and what it does not show is kept for
    /// the next time.
    has_both: bool,
    kept_target: Option<f64>,
    kept_range: (Option<f64>, Option<f64>),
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
        let parts = read_parts(fields)?;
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
        let degrees = Degrees::read(fields)?;
        let own = |celsius: f64| degrees.of_the_device(celsius);
        let start = fields.number("initial")?.unwrap_or_else(|| own(21.0));
        let mut says: [Heard; PARTS] = array::from_fn(|part| match part {
            PRESET_MODE => Heard::Word(NO_PRESET.to_owned()),
            _ if !parts[part].is_assumed => Heard::Nothing,
            TEMPERATURE | LOW | HIGH => Heard::Number(start),
            SWING_MODE | SWING_HORIZONTAL_MODE => Heard::Word("off".to_owned()),
            FAN_MODE => Heard::Word("low".to_owned()),
            _ => Heard::Nothing,
        });
        let swings = ["on", "off"];
        let modes = words("modes", &["auto", "off", "cool", "heat", "dry", "fan_only"])?;
        if !modes.iter().all(|mode| MODES.contains(&&**mode)) {
            return Err(Problem::Value("modes"));
        }
        let has = |mode: &str| modes.iter().any(|known| known == mode);
        let has_both = has("heat_cool") && (has("heat") || has("cool"));
        if parts[MODE].is_assumed {
            let first = modes.first().filter(|_| !has("off"));
            says[MODE] = if modes.is_empty() {
                Heard::Nothing
            } else {
                Heard::Word(first.cloned().unwrap_or_else(|| "off".to_owned()))
            };
        }
        Ok(Self {
            features: features(&parts),
            is_assumed: fields.is("optimistic", false)?,
            degrees,
            modes,
            has_both,
            kept_target: None,
            kept_range: (None, None),
            presets,
            fan_modes: words("fan_modes", &["auto", "low", "medium", "high"])?,
            swing_modes: words("swing_modes", &swings)?,
            swing_horizontal_modes: words("swing_horizontal_modes", &swings)?,
            least: fields.number("min_temp")?.unwrap_or_else(|| own(7.0)),
            most: fields.number("max_temp")?.unwrap_or_else(|| own(35.0)),
            step: fields.number("temp_step")?.unwrap_or(1.0),
            least_humidity,
            most_humidity,
            power: Power::read(fields)?,
            parts,
            says,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        part::topics(&self.parts)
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
        if self.number(part).is_some() {
            self.show_only(part);
        }
        Some(())
    }

    fn look(&self) -> Look {
        let has = |feature: u32| self.features & feature != 0;
        let degrees = |part: usize| json!(self.number(part).map(|value| self.degrees.shown(value)));
        let mut look = Look::new(self.word(MODE))
            .with("hvac_modes", self.modes.clone())
            .with("min_temp", self.degrees.shown(self.least))
            .with("max_temp", self.degrees.shown(self.most))
            .with("target_temp_step", self.step)
            .with("temperature_unit", CELSIUS)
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
            Wish::Mode(mode) => self.choose(MODE, mode, around),
            Wish::Preset(preset) => self.choose(PRESET_MODE, preset, around),
            Wish::FanMode(mode) => self.choose(FAN_MODE, mode, around),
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
                    let degrees = self.within_limits(degrees)?;
                    told.extend(self.tell(part, degrees, Heard::Number(degrees), around)?);
                }
                Ok(told)
            }
            _ => Err(AskError::NotSupported),
        }
    }

    fn take_over(&mut self, before: &Self) {
        self.kept_target = before.kept_target;
        self.kept_range = before.kept_range;
        for part in 0..PARTS {
            let is_known = match &before.says[part] {
                // It shows another one instead.
                Heard::Nothing => {
                    self.has_both && before.has_both && [TEMPERATURE, LOW, HIGH].contains(&part)
                }
                Heard::Number(_) => true,
                Heard::Word(word) => word == NO_PRESET || self.knows(part, word),
            };
            if is_known {
                self.says[part] = before.says[part].clone();
            }
        }
    }
}

/// The template for every part that has none of its own goes to those.
fn read_parts(fields: Fields<'_>) -> Result<[Part; PARTS], Problem> {
    let all = fields.template("value_template")?;
    let mut parts = Part::read_all(fields, NAMES)?;
    for part in &mut parts {
        if part.template.is_none() {
            part.template.clone_from(&all);
        }
    }
    Ok(parts)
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

    /// Tell the device `value` for the part `part`, which is then `then`
    /// unless the device says that itself.
    fn tell(
        &mut self,
        part: usize,
        value: impl Into<Value>,
        then: Heard,
        around: &Around<'_>,
    ) -> Result<Vec<Told>, AskError> {
        let told = self.parts[part].tell(value, around)?;
        if self.parts[part].is_assumed {
            self.says[part] = then;
            if part == MODE {
                self.show_for_mode();
            } else {
                self.show_only(part);
            }
        }
        Ok(vec![told])
    }

    /// `celsius` in the unit of the device, if it is one the device takes. The
    /// ends of what it takes are shown rounded, and what is shown can be asked
    /// for.
    fn within_limits(&self, celsius: f64) -> Result<f64, AskError> {
        let degrees = self.degrees.of_the_device(celsius);
        let shown = |end: f64| self.degrees.shown(end).as_f64().unwrap_or(celsius);
        let is_too_cold = degrees < self.least && celsius < shown(self.least);
        let is_too_warm = degrees > self.most && celsius > shown(self.most);
        if is_too_cold || is_too_warm {
            return Err(AskError::Value);
        }
        Ok(degrees.max(self.least).min(self.most))
    }

    /// There is something new for `part`. If that is the one temperature, the
    /// two go, and the other way round.
    fn show_only(&mut self, part: usize) {
        match part {
            TEMPERATURE => self.keep_range(),
            LOW | HIGH => self.keep_target(),
            _ => {}
        }
    }

    fn keep_target(&mut self) {
        let target = self.number(TEMPERATURE).filter(|_| self.has_both);
        if target.is_some() {
            self.kept_target = target;
            self.says[TEMPERATURE] = Heard::Nothing;
        }
    }

    fn keep_range(&mut self) {
        let range = (self.number(LOW), self.number(HIGH));
        if self.has_both && range != (None, None) {
            self.kept_range = range;
            self.says[LOW] = Heard::Nothing;
            self.says[HIGH] = Heard::Nothing;
        }
    }

    /// Show the temperatures that its mode wants, where the device does not say
    /// them itself.
    fn show_for_mode(&mut self) {
        let wants_range = match self.word(MODE) {
            Some("heat_cool") => true,
            Some("heat" | "cool") => false,
            _ => return,
        };
        if !self.has_both {
            return;
        }
        let heard = |number: Option<f64>| number.map_or(Heard::Nothing, Heard::Number);
        if self.parts[TEMPERATURE].is_assumed {
            if wants_range {
                self.keep_target();
            } else if self.number(TEMPERATURE).is_none() {
                self.says[TEMPERATURE] = heard(self.kept_target);
            }
        }
        if self.parts[LOW].is_assumed && self.parts[HIGH].is_assumed {
            if !wants_range {
                self.keep_range();
            } else if (self.number(LOW), self.number(HIGH)) == (None, None) {
                self.says[LOW] = heard(self.kept_range.0);
                self.says[HIGH] = heard(self.kept_range.1);
            }
        }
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
            return Ok(vec![power.tell(true, around)?]);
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
        let told = power.tell(false, around)?;
        if self.is_assumed {
            self.says[MODE] = Heard::Word("off".to_owned());
        }
        Ok(vec![told])
    }
}

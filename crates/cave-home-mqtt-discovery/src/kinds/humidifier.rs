// SPDX-License-Identifier: Apache-2.0
//! A humidifier, or a device that takes water out of the air
//! (`components/mqtt/humidifier.py`, `components/humidifier/__init__.py`).

use super::part::{self, OnOff, Part};
use super::{Around, Kind, Look, NOTHING, Told, named_with};
use crate::fields::{Fields, Problem, needed};
use crate::template::Said;
use crate::wish::{AskError, Wish};
use crate::{classes, text};
use cave_home_hub::command::Humidifier as HumidifierWish;
use cave_home_hub::feature::humidifier::MODES;

/// What it does at the moment (`HumidifierAction`).
const ACTIONS: [&str; 4] = ["drying", "humidifying", "idle", "off"];

/// The numbers of the parts, in the order in which they are heard.
const STATE: usize = 0;
const ACTION: usize = 1;
const CURRENT: usize = 2;
const TARGET: usize = 3;
const MODE: usize = 4;

const NAMES: [[&str; 4]; 5] = [
    [
        "state_topic",
        "state_value_template",
        "command_topic",
        "command_template",
    ],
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
];

#[derive(Clone)]
pub struct Humidifier {
    class: Option<&'static str>,
    parts: [Part; 5],
    words: OnOff,
    /// What the device says for a humidity or a mode it does not know.
    no_humidity: String,
    no_mode: String,
    least: f64,
    most: f64,
    modes: Vec<String>,
    is_on: Option<bool>,
    action: Option<&'static str>,
    current: Option<u8>,
    target: Option<u8>,
    mode: Option<String>,
}

impl Kind for Humidifier {
    const OWN_ATTRIBUTES: &'static [&'static str] = &[
        "available_modes",
        "humidity",
        "max_humidity",
        "min_humidity",
        "mode",
    ];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let parts = Part::read_all(fields, NAMES)?;
        for part in [STATE, TARGET] {
            needed(NAMES[part][2], parts[part].told_on.as_ref())?;
        }
        let least = fields.number("min_humidity")?.unwrap_or(0.0);
        let most = fields.number("max_humidity")?.unwrap_or(100.0);
        if least < 0.0 || least >= most || most > 100.0 {
            return Err(Problem::NotTogether("min_humidity", "max_humidity"));
        }
        let no_mode = fields.text_or("payload_reset_mode", "None")?;
        let modes = named_with(
            fields,
            "modes",
            "mode_command_topic",
            ("payload_reset_mode", &no_mode),
        )?;
        let class = fields.one_of("device_class", &classes::HUMIDIFIER)?;
        Ok(Self {
            class: if fields.has("device_class") {
                class
            } else {
                Some("humidifier")
            },
            parts,
            words: OnOff::read(fields)?,
            no_humidity: fields.text_or("payload_reset_humidity", "None")?,
            no_mode,
            least,
            most,
            modes,
            is_on: None,
            action: None,
            current: None,
            target: None,
            mode: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        part::topics(&self.parts)
    }

    fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let part = usize::from(part);
        let text = self.parts.get(part)?.heard(said, around)?;
        match part {
            STATE => self.words.hear(&text, &mut self.is_on)?,
            ACTION if text == NOTHING => return None,
            ACTION => {
                self.action = Some(ACTIONS.into_iter().find(|known| *known == text)?);
            }
            CURRENT if text == self.no_humidity => self.current = None,
            CURRENT => self.current = Some(percent(&text)?),
            TARGET if text == self.no_humidity => self.target = None,
            TARGET => {
                let target = percent(&text).filter(|percent| self.has(*percent));
                self.target = Some(target?);
            }
            _ if text == self.no_mode => self.mode = None,
            _ if !self.modes.contains(&text) => return None,
            _ => self.mode = Some(text),
        }
        Some(())
    }

    fn look(&self) -> Look {
        let state = self.is_on.map(|is_on| if is_on { "on" } else { "off" });
        let is_on = self.is_on == Some(true);
        let action = self.action.map(|does| if is_on { does } else { "off" });
        let look = Look::new(state)
            .with("min_humidity", self.least)
            .with("max_humidity", self.most)
            .with_some("action", action)
            .with_some("current_humidity", self.current)
            .with_some("humidity", self.target)
            .with_some("device_class", self.class)
            .assumed(self.parts[STATE].is_assumed);
        if self.modes.is_empty() {
            return look.with("supported_features", 0);
        }
        look.with("supported_features", MODES)
            .with("available_modes", self.modes.clone())
            .with("mode", self.mode.clone())
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Humidifier(wish) = wish else {
            return Err(AskError::NotSupported);
        };
        let told = match wish {
            HumidifierWish::On | HumidifierWish::Off => {
                let is_on = *wish == HumidifierWish::On;
                let told = self.parts[STATE].tell(self.words.word(is_on), around)?;
                if self.parts[STATE].is_assumed {
                    self.is_on = Some(is_on);
                }
                told
            }
            HumidifierWish::Humidity(percent) => {
                let percent = percent.get();
                if !self.has(percent) {
                    return Err(AskError::Value);
                }
                let told = self.parts[TARGET].tell(percent, around)?;
                if self.parts[TARGET].is_assumed {
                    self.target = Some(percent);
                }
                told
            }
            HumidifierWish::Mode(mode) => {
                if !self.modes.contains(mode) {
                    return Err(AskError::Value);
                }
                let told = self.parts[MODE].tell(&**mode, around)?;
                if self.parts[MODE].is_assumed {
                    self.mode = Some(mode.clone());
                }
                told
            }
        };
        Ok(vec![told])
    }

    fn take_over(&mut self, before: &Self) {
        self.is_on = before.is_on;
        self.action = before.action;
        self.current = before.current;
        self.target = before.target.filter(|percent| self.has(*percent));
        let mode = before.mode.as_ref();
        self.mode = mode.filter(|mode| self.modes.contains(mode)).cloned();
    }
}

impl Humidifier {
    fn has(&self, percent: u8) -> bool {
        (self.least..=self.most).contains(&f64::from(percent))
    }
}

/// The humidity in `text`, as a whole number.
fn percent(text: &str) -> Option<u8> {
    let number = text::read_float(text).filter(|number| number.is_finite())?;
    let percent = u8::try_from(text::whole(number.round_ties_even())?).ok();
    percent.filter(|percent| *percent <= 100)
}

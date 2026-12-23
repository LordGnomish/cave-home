// SPDX-License-Identifier: Apache-2.0
//! A fan (`components/mqtt/fan.py`, `components/fan/__init__.py`,
//! `util/percentage.py`).
//!
//! The speeds of the device are the numbers of a range that begins above 0, and
//! the home counts them in percent.

use super::part::{self, OnOff, Part, Scale};
use super::{Around, Kind, LONGEST, Look, Told, named_with};
use crate::fields::{Fields, Problem, needed};
use crate::template::Said;
use crate::text;
use crate::wish::{AskError, Wish};
use cave_home_hub::command::{Direction, Fan as FanWish, Percent};
use cave_home_hub::feature::fan::{
    DIRECTION, OSCILLATE, PRESET_MODE, SET_SPEED, TURN_OFF, TURN_ON,
};

/// The numbers of the parts, in the order in which they are heard.
const STATE: usize = 0;
const SPEED: usize = 1;
const PRESET: usize = 2;
const SWING: usize = 3;
const WAY: usize = 4;

const NAMES: [[&str; 4]; 5] = [
    [
        "state_topic",
        "state_value_template",
        "command_topic",
        "command_template",
    ],
    [
        "percentage_state_topic",
        "percentage_value_template",
        "percentage_command_topic",
        "percentage_command_template",
    ],
    [
        "preset_mode_state_topic",
        "preset_mode_value_template",
        "preset_mode_command_topic",
        "preset_mode_command_template",
    ],
    [
        "oscillation_state_topic",
        "oscillation_value_template",
        "oscillation_command_topic",
        "oscillation_command_template",
    ],
    [
        "direction_state_topic",
        "direction_value_template",
        "direction_command_topic",
        "direction_command_template",
    ],
];

#[derive(Clone)]
pub struct Fan {
    parts: [Part; 5],
    words: OnOff,
    /// The words for turning from side to side, and for not doing so.
    swing: OnOff,
    /// What the device says for a speed or a preset it does not know.
    no_speed: String,
    no_preset: String,
    /// Its range of speeds, with the number below it for off.
    speeds: Scale,
    presets: Vec<String>,
    is_on: Option<bool>,
    speed: Option<u8>,
    preset: Option<String>,
    is_swinging: Option<bool>,
    direction: Option<String>,
}

impl Kind for Fan {
    const OWN_ATTRIBUTES: &'static [&'static str] = &[
        "direction",
        "oscillating",
        "percentage",
        "percentage_step",
        "preset_mode",
        "preset_modes",
    ];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let parts = Part::read_all(fields, NAMES)?;
        needed("command_topic", parts[STATE].told_on.as_ref())?;
        let least = range_end(fields, "speed_range_min", 1)?;
        let most = range_end(fields, "speed_range_max", 100)?;
        if least == 0 {
            return Err(Problem::Value("speed_range_min"));
        }
        if least >= most {
            return Err(Problem::NotTogether("speed_range_min", "speed_range_max"));
        }
        let no_preset = fields.text_or("payload_reset_preset_mode", "None")?;
        let presets = named_with(
            fields,
            "preset_modes",
            "preset_mode_command_topic",
            ("payload_reset_preset_mode", &no_preset),
        )?;
        Ok(Self {
            words: OnOff::read(fields)?,
            swing: OnOff {
                on: fields.text_or("payload_oscillation_on", "oscillate_on")?,
                off: fields.text_or("payload_oscillation_off", "oscillate_off")?,
            },
            no_speed: fields.text_or("payload_reset_percentage", "None")?,
            no_preset,
            speeds: Scale {
                closed: least - 1,
                open: most,
            },
            presets,
            is_on: None,
            speed: None,
            preset: None,
            // Home Assistant takes it that one that will say so does not turn.
            is_swinging: parts[SWING].heard_on.is_some().then_some(false),
            direction: None,
            parts,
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
            SPEED if text == self.no_speed => self.speed = None,
            SPEED => self.speed = Some(self.percent(&text)?),
            PRESET if text == self.no_preset => self.preset = None,
            PRESET if !self.presets.contains(&text) => return None,
            PRESET => self.preset = Some(text),
            SWING => {
                let mut is_swinging = None;
                self.swing.hear(&text, &mut is_swinging)?;
                self.is_swinging = Some(is_swinging?);
            }
            _ if text.len() > LONGEST => return None,
            _ => self.direction = Some(text),
        }
        Some(())
    }

    fn look(&self) -> Look {
        let has = |part: usize| self.parts[part].told_on.is_some();
        let features = [
            (SPEED, SET_SPEED),
            (PRESET, PRESET_MODE),
            (SWING, OSCILLATE),
            (WAY, DIRECTION),
        ]
        .into_iter()
        .filter(|(part, _)| has(*part))
        .fold(TURN_ON | TURN_OFF, |features, (_, feature)| {
            features | feature
        });
        let state = self.is_on.map(|is_on| if is_on { "on" } else { "off" });
        let mut look = Look::new(state)
            .with("supported_features", features)
            .assumed(self.parts[STATE].is_assumed);
        if has(SPEED) {
            let speeds = self.speeds.length().unwrap_or(1.0).min(100.0);
            look = look
                .with("percentage", self.speed)
                .with("percentage_step", 100.0 / speeds);
        }
        if has(SPEED) || has(PRESET) {
            look = look
                .with("preset_modes", self.presets.clone())
                .with("preset_mode", self.preset.clone());
        }
        if has(SWING) {
            look = look.with("oscillating", self.is_swinging);
        }
        if has(WAY) {
            look = look.with("direction", self.direction.clone());
        }
        look
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Fan(wish) = wish else {
            return Err(AskError::NotSupported);
        };
        Ok(match wish {
            FanWish::On { speed, preset } => {
                let mut told = vec![self.switch(true, around)?];
                if let Some(speed) = speed {
                    told.push(self.set_speed(*speed, around)?);
                }
                if let Some(preset) = preset {
                    told.push(self.set_preset(preset, around)?);
                }
                told
            }
            // One that is switched off by a speed of nothing.
            FanWish::Off => vec![self.switch(false, around)?],
            FanWish::Speed(speed) => vec![self.set_speed(*speed, around)?],
            FanWish::Preset(preset) => vec![self.set_preset(preset, around)?],
            FanWish::Oscillate(is_swinging) => {
                let part = &self.parts[SWING];
                let told = part.tell(self.swing.word(*is_swinging), around)?;
                if part.is_assumed {
                    self.is_swinging = Some(*is_swinging);
                }
                vec![told]
            }
            FanWish::Direction(direction) => {
                let word = match direction {
                    Direction::Forward => "forward",
                    Direction::Reverse => "reverse",
                };
                let told = self.parts[WAY].tell(word, around)?;
                if self.parts[WAY].is_assumed {
                    self.direction = Some(word.to_owned());
                }
                vec![told]
            }
        })
    }

    fn take_over(&mut self, before: &Self) {
        self.is_on = before.is_on;
        self.speed = before.speed;
        let preset = before.preset.as_ref();
        self.preset = preset
            .filter(|preset| self.presets.contains(preset))
            .cloned();
        self.is_swinging = before.is_swinging.or(self.is_swinging);
        self.direction.clone_from(&before.direction);
    }
}

fn range_end(fields: Fields<'_>, name: &'static str, default: i32) -> Result<i32, Problem> {
    let end = fields.count(name, 0)?.map(i32::try_from).transpose();
    Ok(end.map_err(|_| Problem::Value(name))?.unwrap_or(default))
}

impl Fan {
    /// The speed `text` of the device in percent, `None` if it has no such
    /// speed.
    fn percent(&self, text: &str) -> Option<u8> {
        let speed = i32::try_from(text::read_whole(text)?).ok()?;
        let percent = text::whole(self.speeds.percent(speed.into())?)?;
        u8::try_from(percent).ok().filter(|percent| *percent <= 100)
    }

    fn switch(&mut self, is_on: bool, around: &Around<'_>) -> Result<Told, AskError> {
        let told = self.parts[STATE].tell(self.words.word(is_on), around)?;
        if self.parts[STATE].is_assumed {
            self.is_on = Some(is_on);
        }
        Ok(told)
    }

    fn set_speed(&mut self, speed: Percent, around: &Around<'_>) -> Result<Told, AskError> {
        let value = self.speeds.value(speed.get()).ceil();
        let told = self.parts[SPEED].tell(text::whole(value), around)?;
        if self.parts[SPEED].is_assumed {
            self.speed = Some(speed.get());
        }
        Ok(told)
    }

    fn set_preset(&mut self, preset: &str, around: &Around<'_>) -> Result<Told, AskError> {
        if !self.presets.iter().any(|known| known == preset) {
            return Err(AskError::Value);
        }
        let told = self.parts[PRESET].tell(preset, around)?;
        if self.parts[PRESET].is_assumed {
            self.preset = Some(preset.to_owned());
        }
        Ok(told)
    }
}

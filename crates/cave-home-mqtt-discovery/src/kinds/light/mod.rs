// SPDX-License-Identifier: Apache-2.0
//! A light (`components/mqtt/light/`, `components/light/__init__.py`).
//!
//! A light says how it is in one of three ways: each part of it on a topic of
//! its own ([`basic`]), all of it as one JSON object ([`json`]), or all of it
//! in a message that templates take apart ([`template`]).

mod basic;
mod json;
mod template;

use super::{Around, Kind, Look, Told};
use crate::colors::{self, HueSaturation, Rgb, Xy};
use crate::fields::{Fields, Problem};
use crate::template::Said;
use crate::wish::{AskError, Wish};
use serde_json::{Value, json};

/// A light can be asked for an effect, for a flash, and to take its time.
const EFFECT: u32 = 4;
const FLASH: u32 = 8;
const TRANSITION: u32 = 32;

/// The warmest and the coldest white of a light that does not say its own, in
/// Kelvin (`DEFAULT_MIN_KELVIN`, `DEFAULT_MAX_KELVIN`).
const WARMEST: u32 = 2000;
const COLDEST: u32 = 6535;

/// What a light shows, or can be told to show, in the order of the alphabet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Mode {
    Brightness,
    ColorTemp,
    Hs,
    OnOff,
    Rgb,
    Rgbw,
    Rgbww,
    White,
    Xy,
}

impl Mode {
    const ALL: [Self; 9] = [
        Self::Brightness,
        Self::ColorTemp,
        Self::Hs,
        Self::OnOff,
        Self::Rgb,
        Self::Rgbw,
        Self::Rgbww,
        Self::White,
        Self::Xy,
    ];

    const fn word(self) -> &'static str {
        match self {
            Self::Brightness => "brightness",
            Self::ColorTemp => "color_temp",
            Self::Hs => "hs",
            Self::OnOff => "onoff",
            Self::Rgb => "rgb",
            Self::Rgbw => "rgbw",
            Self::Rgbww => "rgbww",
            Self::White => "white",
            Self::Xy => "xy",
        }
    }

    fn of(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.word() == word)
    }

    const fn is_color(self) -> bool {
        matches!(
            self,
            Self::Hs | Self::Rgb | Self::Rgbw | Self::Rgbww | Self::Xy
        )
    }
}

/// What a light can do.
#[derive(Clone)]
struct Abilities {
    /// In the order of the alphabet, each once, and never none.
    modes: Vec<Mode>,
    /// The warmest and the coldest white, in Kelvin.
    warmest: u32,
    coldest: u32,
    effects: Option<Vec<String>>,
    features: u32,
}

impl Abilities {
    fn read(fields: Fields<'_>, mut modes: Vec<Mode>, features: u32) -> Result<Self, Problem> {
        modes.sort_unstable();
        // One that is none of these alone.
        let alone = [Mode::Brightness, Mode::OnOff];
        let is_alone = modes.len() == 1;
        let is_colored = modes.iter().any(|mode| mode.is_color());
        if modes.is_empty()
            || (!is_alone && modes.iter().any(|mode| alone.contains(mode)))
            || (modes.contains(&Mode::White) && !is_colored)
        {
            return Err(Problem::Value("supported_color_modes"));
        }
        // A limit in mireds counts, and one in Kelvin if there is none.
        let limit = |mireds, kelvin, default| {
            let mireds = fields.count(mireds, 0)?.filter(|mireds| *mireds > 0);
            let own = fields.count(kelvin, 0)?;
            Ok(mireds.map_or_else(|| own.unwrap_or(default), kelvin_of))
        };
        Ok(Self {
            modes,
            warmest: limit("max_mireds", "min_kelvin", WARMEST)?,
            coldest: limit("min_mireds", "max_kelvin", COLDEST)?,
            effects: fields.texts("effect_list")?,
            features,
        })
    }

    fn has(&self, mode: Mode) -> bool {
        self.modes.contains(&mode)
    }

    const fn can(&self, feature: u32) -> bool {
        self.features & feature != 0
    }

    fn can_be_dimmed(&self) -> bool {
        !self.has(Mode::OnOff)
    }

    /// The mode a light has that can show only one.
    fn only_mode(&self) -> Option<Mode> {
        match self.modes[..] {
            [only] => Some(only),
            _ => None,
        }
    }
}

/// The color temperature in Kelvin for one in mireds.
fn kelvin_of(mireds: u32) -> u32 {
    1_000_000_u32.checked_div(mireds).unwrap_or(0)
}

/// How a light is. What it has said stays when it is off or shows something
/// else.
#[derive(Clone, Default)]
struct State {
    is_on: Option<bool>,
    brightness: Option<u8>,
    mode: Option<Mode>,
    kelvin: Option<u32>,
    hs: Option<HueSaturation>,
    xy: Option<Xy>,
    rgb: Option<Rgb>,
    rgbw: Option<[u8; 4]>,
    rgbww: Option<[u8; 5]>,
    effect: Option<String>,
}

impl State {
    /// `state_attributes` and `capability_attributes` of a light.
    fn look(&self, can: &Abilities) -> Look {
        let is_on = self.is_on == Some(true);
        let mode = self.mode.filter(|_| is_on);
        let mut look = Look::new(self.is_on.map(|is_on| if is_on { "on" } else { "off" }))
            .with(
                "supported_color_modes",
                can.modes.iter().map(|mode| mode.word()).collect::<Vec<_>>(),
            )
            .with("supported_features", can.features)
            .with(
                "color_mode",
                match (is_on, mode) {
                    (false, _) => Value::Null,
                    (true, Some(mode)) => mode.word().into(),
                    (true, None) => "unknown".into(),
                },
            );
        if can.can(EFFECT) {
            look = look
                .with("effect_list", json!(can.effects))
                .with("effect", json!(self.effect.as_ref().filter(|_| is_on)));
        }
        if can.can_be_dimmed() {
            let brightness = self
                .brightness
                .filter(|_| mode.is_some_and(|mode| mode != Mode::OnOff));
            look = look.with("brightness", json!(brightness));
        }
        let is_white = can.has(Mode::ColorTemp);
        if is_white {
            let kelvin = self.kelvin.filter(|_| mode == Some(Mode::ColorTemp));
            look = look
                .with("min_color_temp_kelvin", can.warmest)
                .with("max_color_temp_kelvin", can.coldest)
                .with("color_temp_kelvin", json!(kelvin));
        }
        if is_white || can.modes.iter().any(|mode| mode.is_color()) {
            let shown = mode.and_then(|mode| self.color(mode, can));
            let (hs, rgb, xy) = shown.map_or((None, None, None), |(hs, rgb, xy)| {
                (Some(hs), Some(rgb), Some(xy))
            });
            look = look
                .with("hs_color", json!(hs))
                .with("rgb_color", json!(rgb))
                .with("xy_color", json!(xy));
        }
        if can.has(Mode::Rgbw) {
            let color = self.rgbw.filter(|_| mode == Some(Mode::Rgbw));
            look = look.with("rgbw_color", json!(color));
        }
        if can.has(Mode::Rgbww) {
            let color = self.rgbww.filter(|_| mode == Some(Mode::Rgbww));
            look = look.with("rgbww_color", json!(color));
        }
        look
    }

    /// What the light shows, in the three forms every color has
    /// (`_light_internal_convert_color`).
    fn color(&self, mode: Mode, can: &Abilities) -> Option<(HueSaturation, Rgb, Xy)> {
        let short = |hs: HueSaturation| hs.map(|part| crate::text::rounded(part, 3));
        let from_rgb = |rgb: Rgb| {
            (
                colors::rgb_to_hs(rgb.map(f64::from)),
                rgb,
                colors::rgb_to_xy(rgb),
            )
        };
        let from_hs = |hs: HueSaturation| {
            let rgb = colors::hs_to_rgb(hs);
            (short(hs), rgb, colors::rgb_to_xy(rgb))
        };
        Some(match mode {
            Mode::Hs => from_hs(self.hs?),
            Mode::Xy => {
                let xy = self.xy?;
                let rgb = colors::xy_to_rgb(xy);
                let hs = colors::rgb_to_hs(rgb.map(f64::from));
                (hs, rgb, xy.map(|part| crate::text::rounded(part, 6)))
            }
            Mode::Rgb => from_rgb(self.rgb?),
            Mode::Rgbw => from_rgb(colors::rgbw_to_rgb(self.rgbw?)),
            Mode::Rgbww => from_rgb(colors::rgbww_to_rgb(self.rgbww?, can.warmest, can.coldest)),
            Mode::ColorTemp => {
                let white = colors::temperature_to_rgb(f64::from(self.kelvin?));
                from_hs(colors::rgb_to_hs(white))
            }
            Mode::White | Mode::OnOff | Mode::Brightness => return None,
        })
    }
}

/// `value` as a whole number from 0 to 255, rounded as Python rounds. `None`
/// if it is less than nothing or no number.
fn byte(value: f64) -> Option<u8> {
    let rounded = value.round_ties_even();
    (rounded >= 0.0).then(|| {
        let known = (0..u8::MAX).find(|byte| f64::from(*byte) >= rounded);
        known.unwrap_or(u8::MAX)
    })
}

/// A light in one of the three ways to say how it is.
#[derive(Clone)]
pub enum Light {
    Basic(Box<basic::Basic>),
    Json(Box<json::Json>),
    Template(Box<template::Template>),
}

impl Kind for Light {
    const OWN_ATTRIBUTES: &'static [&'static str] = &[
        "brightness",
        "color_mode",
        "color_temp_kelvin",
        "effect",
        "effect_list",
        "hs_color",
        "max_color_temp_kelvin",
        "min_color_temp_kelvin",
        "rgb_color",
        "rgbw_color",
        "rgbww_color",
        "supported_color_modes",
        "xy_color",
    ];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        match fields.text("schema")?.map(|schema| schema.to_lowercase()) {
            None => basic::Basic::read(fields).map(|light| Self::Basic(Box::new(light))),
            Some(schema) if schema == "basic" => {
                basic::Basic::read(fields).map(|light| Self::Basic(Box::new(light)))
            }
            Some(schema) if schema == "json" => {
                json::Json::read(fields).map(|light| Self::Json(Box::new(light)))
            }
            Some(schema) if schema == "template" => {
                template::Template::read(fields).map(|light| Self::Template(Box::new(light)))
            }
            Some(_) => Err(Problem::Value("schema")),
        }
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        match self {
            Self::Basic(light) => light.topics(),
            Self::Json(light) => light.topics(),
            Self::Template(light) => light.topics(),
        }
    }

    fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        match self {
            Self::Basic(light) => light.hear(part, said, around),
            Self::Json(light) => light.hear(said),
            Self::Template(light) => {
                light.hear(said, around);
                Some(())
            }
        }
    }

    fn look(&self) -> Look {
        match self {
            Self::Basic(light) => light.look(),
            Self::Json(light) => light.look(),
            Self::Template(light) => light.look(),
        }
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let toggled = matches!(wish, Wish::Toggle).then(|| {
            if self.is_on() {
                Wish::TurnOff { transition: None }
            } else {
                Wish::TurnOn(crate::wish::LightWish::default())
            }
        });
        let wish = toggled.as_ref().unwrap_or(wish);
        match self {
            Self::Basic(light) => light.ask(wish, around),
            Self::Json(light) => light.ask(wish),
            Self::Template(light) => light.ask(wish, around),
        }
    }

    fn take_over(&mut self, before: &Self) {
        match (self, before) {
            (Self::Basic(now), Self::Basic(before)) => now.take_over(before),
            (Self::Json(now), Self::Json(before)) => now.take_over(before),
            (Self::Template(now), Self::Template(before)) => now.take_over(before),
            // It says how it is in another way now.
            _ => {}
        }
    }
}

impl Light {
    const fn is_on(&self) -> bool {
        let state = match self {
            Self::Basic(light) => light.state(),
            Self::Json(light) => light.state(),
            Self::Template(light) => light.state(),
        };
        matches!(state.is_on, Some(true))
    }
}

/// Be as `before` was, as far as the light still has it.
fn take_over(now: &mut State, before: &State, can: &Abilities) {
    let mode = before
        .mode
        .filter(|mode| can.has(*mode))
        .or_else(|| can.only_mode());
    *now = State {
        mode,
        ..before.clone()
    };
}

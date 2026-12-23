// SPDX-License-Identifier: Apache-2.0
//! A light that says how it is, and is told what to do, in one JSON object
//! (`components/mqtt/light/schema_json.py`).

use super::super::{Look, Told, is_assumed};
use super::{Abilities, EFFECT, FLASH, Mode, State, TRANSITION, byte};
use crate::fields::{Fields, Problem, needed};
use crate::template::Said;
use crate::text;
use crate::wish::{AskError, Color, Flash, LightWish, Wish};
use serde_json::Value;

/// The most bytes the name of an effect can have.
const LONGEST_EFFECT: usize = 255;

#[derive(Clone)]
pub struct Json {
    command_topic: String,
    state_topic: Option<String>,
    is_assumed: bool,
    /// Whether a color is told as it is, and the brightness by itself.
    has_brightness: bool,
    brightness_scale: u32,
    white_scale: u32,
    is_in_kelvin: bool,
    /// Seconds.
    short_flash: u32,
    long_flash: u32,
    can: Abilities,
    state: State,
}

impl Json {
    pub fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let has_brightness = fields.is("brightness", false)?;
        let modes = match fields.texts("supported_color_modes")? {
            Some(words) => {
                let modes: Option<Vec<Mode>> = words.iter().map(|word| Mode::of(word)).collect();
                let mut modes = modes.ok_or(Problem::Value("supported_color_modes"))?;
                modes.sort_unstable();
                if modes.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(Problem::Value("supported_color_modes"));
                }
                modes
            }
            None if has_brightness => vec![Mode::Brightness],
            None => vec![Mode::OnOff],
        };
        let mut features = 0;
        for (name, default, feature) in [
            ("effect", false, EFFECT),
            ("flash", true, FLASH),
            ("transition", true, TRANSITION),
        ] {
            if fields.is(name, default)? {
                features |= feature;
            }
        }
        let state_topic = fields.heard_on("state_topic")?;
        let can = Abilities::read(fields, modes, features)?;
        Ok(Self {
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            has_brightness,
            brightness_scale: fields.count("brightness_scale", 1)?.unwrap_or(255),
            white_scale: fields.count("white_scale", 1)?.unwrap_or(255),
            is_in_kelvin: fields.is("color_temp_kelvin", false)?,
            short_flash: fields.count("flash_time_short", 0)?.unwrap_or(2),
            long_flash: fields.count("flash_time_long", 0)?.unwrap_or(10),
            state: State {
                mode: can.only_mode(),
                ..State::default()
            },
            can,
        })
    }

    pub fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    pub(super) const fn state(&self) -> &State {
        &self.state
    }

    pub fn hear(&mut self, said: &Said<'_>) -> Option<()> {
        let said = said.json()?.as_object()?;
        match said.get("state")? {
            Value::Null => self.state.is_on = None,
            Value::String(word) if word == "ON" => self.state.is_on = Some(true),
            Value::String(word) if word == "OFF" => self.state.is_on = Some(false),
            _ => {}
        }
        if let Some(mode) = said.get("color_mode") {
            // A color that is not whole is none, and the rest counts.
            let mode = mode.as_str().and_then(Mode::of);
            if let Some(mode) = mode.filter(|mode| self.can.has(*mode)) {
                let _ = self.hear_color(mode, said);
            }
        }
        if self.can.can_be_dimmed() {
            let value = said.get("brightness").and_then(Value::as_f64);
            if let Some(value) = value.filter(|value| *value != 0.0) {
                let value = value * 255.0 / f64::from(self.brightness_scale);
                self.state.brightness = byte(value.max(1.0));
            }
        }
        if let Some(effect) = said.get("effect").filter(|_| self.can.can(EFFECT)) {
            let effect = effect
                .as_str()
                .filter(|effect| effect.len() <= LONGEST_EFFECT);
            self.state.effect = effect.map(str::to_owned);
        }
        Some(())
    }

    fn hear_color(&mut self, mode: Mode, said: &serde_json::Map<String, Value>) -> Option<()> {
        let color = said.get("color");
        let float = |name: &str| match color?.get(name)? {
            Value::String(text) => text::read_float(text),
            value => value.as_f64(),
        };
        let channel = |name: &str| {
            let value = float(name).filter(|value| (0.0..256.0).contains(value))?;
            byte(value.trunc())
        };
        match mode {
            Mode::ColorTemp => {
                let value = said
                    .get("color_temp")?
                    .as_f64()
                    .filter(|value| *value > 0.0)?;
                let kelvin = if self.is_in_kelvin {
                    value
                } else {
                    crate::colors::mired(value)
                };
                self.state.kelvin = Some(u32::try_from(text::whole(kelvin)?).ok()?);
            }
            Mode::Hs => self.state.hs = Some([float("h")?, float("s")?]),
            Mode::Xy => self.state.xy = Some([float("x")?, float("y")?]),
            Mode::Rgb => {
                self.state.rgb = Some([channel("r")?, channel("g")?, channel("b")?]);
            }
            Mode::Rgbw => {
                let rgbw = [channel("r")?, channel("g")?, channel("b")?, channel("w")?];
                self.state.rgbw = Some(rgbw);
            }
            Mode::Rgbww => {
                self.state.rgbww = Some([
                    channel("r")?,
                    channel("g")?,
                    channel("b")?,
                    channel("c")?,
                    channel("w")?,
                ]);
            }
            Mode::White => {}
            // Home Assistant takes no notice of these either.
            Mode::OnOff | Mode::Brightness => return None,
        }
        self.state.mode = Some(mode);
        Some(())
    }

    pub fn look(&self) -> Look {
        self.state.look(&self.can).assumed(self.is_assumed)
    }

    pub fn ask(&mut self, wish: &Wish) -> Result<Vec<Told>, AskError> {
        let mut message = Message::default();
        match wish {
            Wish::TurnOn(light) => {
                message.say("state", "ON");
                self.turn_on(light, &mut message)?;
            }
            Wish::TurnOff { transition, flash } => {
                message.say("state", "OFF");
                if let Some(seconds) = transition.filter(|_| self.can.can(TRANSITION)) {
                    message.say("transition", seconds);
                }
                self.tell_flash(*flash, &mut message);
                if self.is_assumed {
                    self.state.is_on = Some(false);
                }
            }
            _ => return Err(AskError::NotSupported),
        }
        Ok(vec![(self.command_topic.clone(), message.done())])
    }

    fn turn_on(&mut self, wish: &LightWish, message: &mut Message) -> Result<(), AskError> {
        let mut brightness = wish.brightness.filter(|_| self.can.can_be_dimmed());
        if let Some(color) = wish.color {
            self.tell_color(color, &mut brightness, message)?;
        }
        if let Some(seconds) = wish.transition.filter(|_| self.can.can(TRANSITION)) {
            message.say("transition", seconds);
        }
        self.tell_flash(wish.flash, message);
        if let Some(brightness) = brightness {
            let value = f64::from(brightness) * f64::from(self.brightness_scale) / 255.0;
            // Never 0, which would be off.
            message.say_whole("brightness", value.round_ties_even().max(1.0));
            if self.is_assumed {
                self.state.brightness = Some(brightness);
            }
        }
        if let Some(kelvin) = wish.kelvin {
            if !self.can.has(Mode::ColorTemp) {
                return Err(AskError::NotSupported);
            }
            let value = if self.is_in_kelvin {
                kelvin
            } else {
                super::kelvin_of(kelvin)
            };
            message.say("color_temp", value);
            if self.is_assumed {
                self.state.kelvin = Some(kelvin);
                self.state.mode = Some(Mode::ColorTemp);
            }
        }
        if let Some(effect) = &wish.effect {
            if !self.can.can(EFFECT) {
                return Err(AskError::NotSupported);
            }
            message.say("effect", &**effect);
            if self.is_assumed {
                self.state.effect = Some(effect.clone());
            }
        }
        if let Some(white) = wish.white {
            if !self.can.has(Mode::White) {
                return Err(AskError::NotSupported);
            }
            let scale = f64::from(self.white_scale);
            let value = (f64::from(white) / 255.0 * scale).round_ties_even();
            message.say_whole("white", value.clamp(1.0, scale));
            if self.is_assumed {
                self.state.mode = Some(Mode::White);
                self.state.brightness = Some(white);
            }
        }
        if self.is_assumed {
            self.state.is_on = Some(true);
        }
        Ok(())
    }

    fn tell_flash(&self, flash: Option<Flash>, message: &mut Message) {
        if let Some(flash) = flash.filter(|_| self.can.can(FLASH)) {
            let seconds = match flash {
                Flash::Short => self.short_flash,
                Flash::Long => self.long_flash,
            };
            message.say("flash", seconds);
        }
    }

    /// Say `color`. Where a light has no brightness of its own the color is
    /// as dark as it is to be, and `brightness` is gone.
    fn tell_color(
        &mut self,
        color: Color,
        brightness: &mut Option<u8>,
        message: &mut Message,
    ) -> Result<(), AskError> {
        let mode = match color {
            Color::Hs(_) => Mode::Hs,
            Color::Xy(_) => Mode::Xy,
            Color::Rgb(_) => Mode::Rgb,
            Color::Rgbw(_) => Mode::Rgbw,
            Color::Rgbww(_) => Mode::Rgbww,
        };
        if !self.can.has(mode) {
            return Err(AskError::NotSupported);
        }
        let is_dark = !self.has_brightness && !matches!(mode, Mode::Hs | Mode::Xy);
        let level = if is_dark { brightness.take() } else { None };
        let level = level.unwrap_or(u8::MAX);
        let dark = |channel: u8| byte(f64::from(channel) / 255.0 * f64::from(level)).unwrap_or(0);
        let named = |names: &str, values: &[Value]| {
            let mut color = Message::default();
            for (name, value) in names.split(' ').zip(values) {
                color.say(name, value.clone());
            }
            color.done()
        };
        let channels = |names: &str, color: &[u8]| {
            let values: Vec<Value> = color.iter().map(|channel| dark(*channel).into()).collect();
            named(names, &values)
        };
        let text = match &color {
            Color::Hs(color) => named("h s", &color.map(Value::from)),
            Color::Xy(color) => named("x y", &color.map(Value::from)),
            Color::Rgb(color) => channels("r g b", color),
            Color::Rgbw(color) => channels("r g b w", color),
            Color::Rgbww(color) => channels("r g b c w", color),
        };
        message.say_json("color", &text);
        if self.is_assumed {
            self.state.mode = Some(mode);
            match color {
                Color::Hs(color) => self.state.hs = Some(color),
                Color::Xy(color) => self.state.xy = Some(color),
                Color::Rgb(color) => self.state.rgb = Some(color.map(dark)),
                Color::Rgbw(color) => self.state.rgbw = Some(color.map(dark)),
                Color::Rgbww(color) => self.state.rgbww = Some(color.map(dark)),
            }
        }
        Ok(())
    }

    pub(super) fn take_over(&mut self, before: &State) {
        super::take_over(&mut self.state, before, &self.can);
    }
}

/// A JSON object whose names stand in the order in which they were said.
#[derive(Default)]
struct Message(String);

impl Message {
    fn say(&mut self, name: &str, value: impl Into<Value>) {
        self.say_json(name, &value.into().to_string());
    }

    /// A number that is whole.
    fn say_whole(&mut self, name: &str, value: f64) {
        self.say_json(name, &format!("{value:.0}"));
    }

    fn say_json(&mut self, name: &str, value: &str) {
        self.0.push(if self.0.is_empty() { '{' } else { ',' });
        for part in ["\"", name, "\":", value] {
            self.0.push_str(part);
        }
    }

    fn done(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

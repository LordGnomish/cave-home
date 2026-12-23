// SPDX-License-Identifier: Apache-2.0
//! A light that says how it is, and is told what to do, in one message of its
//! own form, with a template for each part of it
//! (`components/mqtt/light/schema_template.py`).

use super::super::{Around, Look, NOTHING, Told, heard_if_there, is_assumed, worded};
use super::{Abilities, EFFECT, FLASH, Mode, State, TRANSITION, kelvin_of};
use crate::colors;
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template as Pattern};
use crate::text;
use crate::wish::{AskError, Color, Flash, LightWish, Wish};
use minijinja::Value;

/// What the templates for the commands can use.
const OWN: [&str; 11] = [
    "state",
    "brightness",
    "color_temp",
    "red",
    "green",
    "blue",
    "hue",
    "sat",
    "effect",
    "flash",
    "transition",
];

type Values = Vec<(&'static str, Value)>;

#[derive(Clone)]
pub struct Template {
    command_topic: String,
    state_topic: Option<String>,
    on: Pattern,
    off: Pattern,
    is_on: Option<Pattern>,
    brightness: Option<Pattern>,
    color_temp: Option<Pattern>,
    /// Red, green and blue, if there is one for each.
    color: Option<[Pattern; 3]>,
    effect: Option<Pattern>,
    is_in_kelvin: bool,
    is_assumed: bool,
    can: Abilities,
    state: State,
}

impl Template {
    pub fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let command = |name| needed(name, fields.template_with(name, &OWN)?);
        let brightness = fields.template("brightness_template")?;
        let color_temp = fields.template("color_temp_template")?;
        let red = fields.template("red_template")?;
        let green = fields.template("green_template")?;
        let blue = fields.template("blue_template")?;
        let color = red
            .zip(green)
            .zip(blue)
            .map(|((red, green), blue)| [red, green, blue]);
        let mut modes = Vec::new();
        if color_temp.is_some() {
            modes.push(Mode::ColorTemp);
        }
        if color.is_some() {
            modes.push(Mode::Hs);
        }
        if modes.is_empty() {
            modes.push(if brightness.is_some() {
                Mode::Brightness
            } else {
                Mode::OnOff
            });
        }
        let mut can = Abilities::read(fields, modes, FLASH | TRANSITION)?;
        if can.effects.is_some() {
            can.features |= EFFECT;
        }
        let state_topic = fields.heard_on("state_topic")?;
        let is_on = fields.template("state_template")?;
        Ok(Self {
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            on: command("command_on_template")?,
            off: command("command_off_template")?,
            is_assumed: is_assumed(fields, state_topic.as_ref())? || is_on.is_none(),
            state_topic,
            is_on,
            brightness,
            color_temp,
            color,
            effect: fields.template("effect_template")?,
            is_in_kelvin: fields.is("color_temp_kelvin", false)?,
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

    /// Each part counts by itself: one that cannot be read is as it was.
    pub fn hear(&mut self, said: &Said<'_>, around: &Around<'_>) {
        let read = |pattern: &Pattern| {
            heard_if_there(Some(pattern), said, around).filter(|text| !text.is_empty())
        };
        let word = self
            .is_on
            .as_ref()
            .map_or_else(|| Some(said.text.to_string()), read);
        match word.as_deref() {
            Some("on") => self.state.is_on = Some(true),
            Some("off") => self.state.is_on = Some(false),
            Some(NOTHING) => self.state.is_on = None,
            _ => {}
        }
        let brightness = self.brightness.as_ref().and_then(read);
        let brightness = brightness.and_then(|text| text::read_whole(&text));
        if let Some(value) = brightness.filter(|value| *value > 0) {
            self.state.brightness = Some(u8::try_from(value).unwrap_or(u8::MAX));
        }
        if let Some(text) = self.color_temp.as_ref().and_then(read) {
            let kelvin = self.read_kelvin(&text);
            if text == NOTHING || kelvin.is_some() {
                self.state.kelvin = kelvin;
                self.update_mode();
            }
        }
        let color = self.color.as_ref().map(|color| color.each_ref().map(read));
        if let Some([Some(red), Some(green), Some(blue)]) = color {
            let color = [red, green, blue];
            let hs = read_color(&color);
            if hs.is_some() || color.iter().all(|text| text == NOTHING) {
                self.state.hs = hs;
                self.update_mode();
            }
        }
        let known = self.can.effects.as_deref().unwrap_or_default();
        let effect = self.effect.as_ref().and_then(read);
        if let Some(effect) = effect.filter(|effect| known.contains(effect)) {
            self.state.effect = Some(effect);
        }
    }

    fn read_kelvin(&self, text: &str) -> Option<u32> {
        let value = u32::try_from(text::read_whole(text)?).ok()?;
        let kelvin = if self.is_in_kelvin {
            value
        } else {
            kelvin_of(value)
        };
        (kelvin > 0).then_some(kelvin)
    }

    /// Of a light with both, a color it has counts more than a white.
    fn update_mode(&mut self) {
        let shown = if self.state.hs.is_some() {
            Mode::Hs
        } else {
            Mode::ColorTemp
        };
        self.state.mode = Some(self.can.only_mode().unwrap_or(shown));
    }

    pub fn look(&self) -> Look {
        self.state.look(&self.can).assumed(self.is_assumed)
    }

    pub fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let payload = match wish {
            Wish::TurnOn(light) => {
                let own = self.turn_on(light)?;
                worded(Some(&self.on), (), around, own)?
            }
            Wish::TurnOff { transition, .. } => {
                let mut own: Values = vec![("state", false.into())];
                own.extend(transition.map(|seconds| ("transition", seconds.into())));
                if self.is_assumed {
                    self.state.is_on = Some(false);
                }
                worded(Some(&self.off), (), around, own)?
            }
            _ => return Err(AskError::NotSupported),
        };
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn turn_on(&mut self, wish: &LightWish) -> Result<Values, AskError> {
        if wish.white.is_some() {
            return Err(AskError::NotSupported);
        }
        let mut own: Values = vec![("state", true.into())];
        if let Some(brightness) = wish.brightness.filter(|_| self.can.can_be_dimmed()) {
            own.push(("brightness", brightness.into()));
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
                kelvin_of(kelvin)
            };
            own.push(("color_temp", value.into()));
            if self.is_assumed {
                self.state.kelvin = Some(kelvin);
                self.state.hs = None;
                self.update_mode();
            }
        }
        if let Some(color) = wish.color {
            let Color::Hs(color) = color else {
                return Err(AskError::NotSupported);
            };
            if !self.can.has(Mode::Hs) {
                return Err(AskError::NotSupported);
            }
            // Where nothing else says how bright it is, the color does.
            let level = if self.brightness.is_some() {
                None
            } else {
                wish.brightness.or(self.state.brightness)
            };
            let [red, green, blue] = colors::hsv_to_rgb(color, level.unwrap_or(u8::MAX));
            let [hue, sat] = color;
            own.extend([("red", red), ("green", green), ("blue", blue)].map(channel));
            own.extend([("hue", hue.into()), ("sat", sat.into())]);
            if self.is_assumed {
                self.state.kelvin = None;
                self.state.hs = Some(color);
                self.update_mode();
            }
        }
        if let Some(effect) = &wish.effect {
            if !self.can.can(EFFECT) {
                return Err(AskError::NotSupported);
            }
            own.push(("effect", effect.as_str().into()));
            if self.is_assumed {
                self.state.effect = Some(effect.clone());
            }
        }
        if let Some(flash) = wish.flash {
            let word = match flash {
                Flash::Short => "short",
                Flash::Long => "long",
            };
            own.push(("flash", word.into()));
        }
        own.extend(
            wish.transition
                .map(|seconds| ("transition", seconds.into())),
        );
        if self.is_assumed {
            self.state.is_on = Some(true);
        }
        Ok(own)
    }

    pub(super) fn take_over(&mut self, before: &State) {
        super::take_over(&mut self.state, before, &self.can);
    }
}

fn channel((name, value): (&'static str, u8)) -> (&'static str, Value) {
    (name, value.into())
}

fn read_color(color: &[String; 3]) -> Option<colors::HueSaturation> {
    let mut rgb = [0.0; 3];
    for (channel, text) in rgb.iter_mut().zip(color) {
        let value = u8::try_from(text::read_whole(text)?).ok()?;
        *channel = f64::from(value);
    }
    Some(colors::rgb_to_hs(rgb))
}

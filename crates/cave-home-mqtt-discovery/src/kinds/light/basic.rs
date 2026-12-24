// SPDX-License-Identifier: Apache-2.0
//! A light that says each part of its state on a topic of its own
//! (`components/mqtt/light/schema_basic.py`).

use super::super::{Around, LONGEST, Look, NOTHING, Told, heard, heard_if_there, worded};
use super::{Abilities, EFFECT, Mode, State, byte};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::text;
use crate::wish::{AskError, Color, LightWish, Wish};
use minijinja::Value;

/// When the device is told to be on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnCommand {
    First,
    Last,
    /// Its brightness is enough.
    Brightness,
}

/// One part of a light, with its topics and templates.
#[derive(Clone, Default)]
struct Part {
    heard_on: Option<String>,
    template: Option<Template>,
    told_on: Option<String>,
    command_template: Option<Template>,
    /// Whether the home assumes that the light did what it was told.
    is_assumed: bool,
}

/// The names of the fields for one part.
struct Names {
    heard_on: &'static str,
    template: &'static str,
    told_on: &'static str,
    command_template: &'static str,
    /// What the template for a command can use.
    own: &'static [&'static str],
}

macro_rules! names {
    ($part:literal, $own:expr) => {
        Names {
            heard_on: concat!($part, "_state_topic"),
            template: concat!($part, "_value_template"),
            told_on: concat!($part, "_command_topic"),
            command_template: concat!($part, "_command_template"),
            own: $own,
        }
    };
}

impl Part {
    fn read(fields: Fields<'_>, names: &Names) -> Result<Self, Problem> {
        let heard_on = fields.heard_on(names.heard_on)?;
        Ok(Self {
            is_assumed: fields.is("optimistic", false)? || heard_on.is_none(),
            heard_on,
            template: fields.template(names.template)?,
            told_on: fields.told_on(names.told_on)?,
            command_template: fields.template_with(names.command_template, names.own)?,
        })
    }
}

/// The numbers of the parts, in the order in which they are heard.
const STATE: usize = 0;
const BRIGHTNESS: usize = 1;
const RGB: usize = 2;
const RGBW: usize = 3;
const RGBWW: usize = 4;
const COLOR_MODE: usize = 5;
const COLOR_TEMP: usize = 6;
const EFFECTS: usize = 7;
const HS: usize = 8;
const XY: usize = 9;

#[derive(Clone)]
pub struct Basic {
    parts: [Part; 10],
    white_topic: Option<String>,
    white_scale: u32,
    brightness_scale: u32,
    is_in_kelvin: bool,
    on_command: OnCommand,
    on: String,
    off: String,
    can: Abilities,
    state: State,
}

impl Basic {
    pub fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let named = [
            names!("color_mode", &[]),
            names!("brightness", &[]),
            names!("rgb", &["red", "green", "blue"]),
            names!("rgbw", &["red", "green", "blue", "white"]),
            names!(
                "rgbww",
                &["red", "green", "blue", "cold_white", "warm_white"]
            ),
            names!("color_mode", &[]),
            names!("color_temp", &[]),
            names!("effect", &[]),
            names!("hs", &["hue", "sat"]),
            names!("xy", &["x", "y"]),
        ];
        let mut parts: [Part; 10] = Default::default();
        for (part, names) in parts.iter_mut().zip(&named).skip(1) {
            *part = Part::read(fields, names)?;
        }
        let state_topic = fields.heard_on("state_topic")?;
        parts[STATE] = Part {
            is_assumed: fields.is("optimistic", false)? || state_topic.is_none(),
            heard_on: state_topic,
            template: fields.template("state_value_template")?,
            told_on: Some(needed("command_topic", fields.told_on("command_topic")?)?),
            command_template: None,
        };
        // No topic of its own to set the brightness: then the color says it,
        // and one that is heard does.
        if parts[BRIGHTNESS].told_on.is_none() {
            let is_optimistic = fields.is("optimistic", false)?;
            parts[BRIGHTNESS].is_assumed = is_optimistic || parts[RGB].heard_on.is_none();
        }
        let white_topic = fields.told_on("white_command_topic")?;
        let modes = Self::modes(&parts, white_topic.is_some());
        let features = if parts[EFFECTS].told_on.is_some() {
            EFFECT
        } else {
            0
        };
        let can = Abilities::read(fields, modes, features)?;
        let on_command = match fields.text("on_command_type")?.as_deref() {
            None | Some("last") => OnCommand::Last,
            Some("first") => OnCommand::First,
            Some("brightness") => OnCommand::Brightness,
            Some(_) => return Err(Problem::Value("on_command_type")),
        };
        Ok(Self {
            parts,
            white_topic,
            white_scale: fields.count("white_scale", 1)?.unwrap_or(255),
            brightness_scale: fields.count("brightness_scale", 1)?.unwrap_or(255),
            is_in_kelvin: fields.is("color_temp_kelvin", false)?,
            on_command,
            on: fields.text_or("payload_on", "ON")?,
            off: fields.text_or("payload_off", "OFF")?,
            state: State {
                mode: can.only_mode(),
                ..State::default()
            },
            can,
        })
    }

    /// What a light can show that is told the colors `parts` have topics for.
    fn modes(parts: &[Part; 10], has_white: bool) -> Vec<Mode> {
        let colors = [
            (COLOR_TEMP, Mode::ColorTemp),
            (HS, Mode::Hs),
            (RGB, Mode::Rgb),
            (RGBW, Mode::Rgbw),
            (RGBWW, Mode::Rgbww),
            (XY, Mode::Xy),
        ];
        let mut modes: Vec<Mode> = colors
            .into_iter()
            .filter(|(part, _)| parts[*part].told_on.is_some())
            .map(|(_, mode)| mode)
            .collect();
        if has_white {
            modes.push(Mode::White);
        }
        if modes.is_empty() {
            modes.push(if parts[BRIGHTNESS].told_on.is_some() {
                Mode::Brightness
            } else {
                Mode::OnOff
            });
        }
        modes
    }

    pub fn topics(&self) -> Vec<(&str, u8)> {
        let parts = (0_u8..).zip(&self.parts);
        parts
            .filter_map(|(number, part)| Some((part.heard_on.as_deref()?, number)))
            .collect()
    }

    pub(super) const fn state(&self) -> &State {
        &self.state
    }

    pub fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let part = usize::from(part);
        let template = self.parts.get(part)?.template.as_ref();
        if part == STATE {
            let text = heard(template, said, around)?;
            self.state.is_on = match &*text {
                "" => return None,
                text if text == self.on => Some(true),
                text if text == self.off => Some(false),
                NOTHING => None,
                _ => return None,
            };
            return Some(());
        }
        let text = heard_if_there(template, said, around).filter(|text| !text.is_empty())?;
        match part {
            BRIGHTNESS => {
                let value = text::read_float(&text).filter(|value| *value > 0.0)?;
                let share = value / f64::from(self.brightness_scale);
                self.state.brightness = Some(byte(share * 255.0)?);
            }
            RGB => {
                let color = self.color(numbers(&text)?, Mode::Rgb, |color| color)?;
                self.state.rgb = Some(color);
            }
            RGBW => {
                let color = self.color(numbers(&text)?, Mode::Rgbw, crate::colors::rgbw_to_rgb)?;
                self.state.rgbw = Some(color);
            }
            RGBWW => {
                let (warmest, coldest) = (self.can.warmest, self.can.coldest);
                let to_rgb = |color| crate::colors::rgbww_to_rgb(color, warmest, coldest);
                let color = self.color(numbers(&text)?, Mode::Rgbww, to_rgb)?;
                self.state.rgbww = Some(color);
            }
            COLOR_MODE => {
                self.state.mode = Some(Mode::of(&text).filter(|mode| self.can.has(*mode))?);
            }
            COLOR_TEMP => {
                let value = u32::try_from(text::read_whole(&text)?)
                    .ok()
                    .filter(|v| *v > 0)?;
                self.state.kelvin = Some(if self.is_in_kelvin {
                    value
                } else {
                    super::kelvin_of(value)
                });
                self.shows(Mode::ColorTemp);
            }
            EFFECTS if text.len() > LONGEST => return None,
            EFFECTS => self.state.effect = Some(text),
            HS => {
                self.state.hs = Some(floats(&text)?);
                self.shows(Mode::Hs);
            }
            XY => {
                self.state.xy = Some(floats(&text)?);
                self.shows(Mode::Xy);
            }
            _ => return None,
        }
        Some(())
    }

    /// The light shows `mode`, unless it says that itself.
    fn shows(&mut self, mode: Mode) {
        if self.parts[COLOR_MODE].is_assumed && self.can.has(mode) {
            self.state.mode = Some(mode);
        }
    }

    /// The color a light has said. Where nothing else says how bright it is,
    /// the color does, and is then shown at its brightest.
    fn color<const N: usize>(
        &mut self,
        color: [u8; N],
        mode: Mode,
        to_rgb: impl Fn([u8; N]) -> [u8; 3],
    ) -> Option<[u8; N]> {
        self.shows(mode);
        if self.parts[BRIGHTNESS].heard_on.is_some() {
            return Some(color);
        }
        let brightness = to_rgb(color).into_iter().max().filter(|most| *most > 0)?;
        self.state.brightness = Some(brightness);
        let share = |channel: u8| f64::from(channel) / f64::from(brightness) * 255.0;
        Some(color.map(|channel| byte(share(channel)).unwrap_or(0)))
    }

    pub fn look(&self) -> Look {
        self.state
            .look(&self.can)
            .assumed(self.parts[STATE].is_assumed)
    }

    pub fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        match wish {
            Wish::TurnOn(light) => self.turn_on(light, around),
            Wish::TurnOff { .. } => {
                if self.parts[STATE].is_assumed {
                    self.state.is_on = Some(false);
                }
                Ok(self.tell(STATE, self.off.clone()).into_iter().collect())
            }
            _ => Err(AskError::NotSupported),
        }
    }

    /// `payload` for the topic of `part`.
    fn tell(&self, part: usize, payload: String) -> Option<Told> {
        Some((self.parts[part].told_on.clone()?, payload))
    }

    /// `value` for the topic of `part`, in the words of the device.
    fn word(
        &self,
        part: usize,
        value: impl Into<Value>,
        around: &Around<'_>,
        own: Vec<(&'static str, Value)>,
    ) -> Result<Told, AskError> {
        let template = self.parts[part].command_template.as_ref();
        let payload = worded(template, value, around, own)?;
        self.tell(part, payload).ok_or(AskError::NotSupported)
    }

    fn turn_on(&mut self, wish: &LightWish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let mut told = Vec::new();
        let mut brightness = wish.brightness.filter(|_| self.can.can_be_dimmed());
        if self.on_command == OnCommand::First {
            told.extend(self.tell(STATE, self.on.clone()));
        } else if self.on_command == OnCommand::Brightness
            && brightness.is_none()
            && wish.white.is_none()
        {
            brightness = Some(self.state.brightness.unwrap_or(u8::MAX));
        }
        if let Some(color) = wish.color {
            told.push(self.tell_color(color, brightness, around)?);
        }
        if let Some(value) = brightness {
            told.extend(self.tell_brightness(value, wish.color, around)?);
        }
        if let Some(kelvin) = wish.kelvin {
            let value = if self.is_in_kelvin {
                kelvin
            } else {
                super::kelvin_of(kelvin)
            };
            told.push(self.word(COLOR_TEMP, value, around, Vec::new())?);
            if self.parts[COLOR_TEMP].is_assumed {
                self.state.kelvin = Some(kelvin);
                self.shows(Mode::ColorTemp);
            }
        }
        if let Some(effect) = &wish.effect {
            if self.parts[EFFECTS].told_on.is_none() {
                return Err(AskError::NotSupported);
            }
            let known = self.can.effects.as_deref().unwrap_or_default();
            if !known.contains(effect) {
                return Err(AskError::Value);
            }
            told.push(self.word(EFFECTS, &**effect, around, Vec::new())?);
            if self.parts[EFFECTS].is_assumed {
                self.state.effect = Some(effect.clone());
            }
        }
        if let Some(white) = wish.white {
            let topic = self.white_topic.clone().ok_or(AskError::NotSupported)?;
            let scale = f64::from(self.white_scale);
            let value = (f64::from(white) / 255.0 * scale)
                .round_ties_even()
                .min(scale);
            told.push((topic, format!("{value:.0}")));
            if self.parts[BRIGHTNESS].is_assumed {
                self.state.brightness = Some(white);
                self.shows(Mode::White);
            }
        }
        if self.on_command == OnCommand::Last {
            told.extend(self.tell(STATE, self.on.clone()));
        }
        if self.parts[STATE].is_assumed {
            self.state.is_on = Some(true);
        }
        Ok(told)
    }

    /// `color` for the device, darker if nothing else says how bright it is
    /// to be (`scale_rgbx`).
    fn scaled<const N: usize>(&self, color: [u8; N], brightness: Option<u8>) -> [u8; N] {
        let brightness = if self.parts[BRIGHTNESS].told_on.is_some() {
            u8::MAX
        } else {
            brightness.or(self.state.brightness).unwrap_or(u8::MAX)
        };
        darker(color, brightness)
    }

    fn tell_color(
        &mut self,
        color: Color,
        brightness: Option<u8>,
        around: &Around<'_>,
    ) -> Result<Told, AskError> {
        let (part, mode) = match color {
            Color::Hs(_) => (HS, Mode::Hs),
            Color::Xy(_) => (XY, Mode::Xy),
            Color::Rgb(_) => (RGB, Mode::Rgb),
            Color::Rgbw(_) => (RGBW, Mode::Rgbw),
            Color::Rgbww(_) => (RGBWW, Mode::Rgbww),
        };
        let told = match color {
            Color::Hs([hue, sat]) => {
                let own = vec![("hue", hue.into()), ("sat", sat.into())];
                self.word(part, pair([hue, sat]), around, own)?
            }
            Color::Xy([x, y]) => {
                let own = vec![("x", x.into()), ("y", y.into())];
                self.word(part, pair([x, y]), around, own)?
            }
            Color::Rgb(color) => {
                self.word_channels(part, &self.scaled(color, brightness), around)?
            }
            Color::Rgbw(color) => {
                self.word_channels(part, &self.scaled(color, brightness), around)?
            }
            Color::Rgbww(color) => {
                self.word_channels(part, &self.scaled(color, brightness), around)?
            }
        };
        if self.parts[part].is_assumed {
            match color {
                Color::Hs(color) => self.state.hs = Some(color),
                Color::Xy(color) => self.state.xy = Some(color),
                Color::Rgb(color) => self.state.rgb = Some(color),
                Color::Rgbw(color) => self.state.rgbw = Some(color),
                Color::Rgbww(color) => self.state.rgbww = Some(color),
            }
            self.shows(mode);
        }
        Ok(told)
    }

    /// The channels of a color with commas between them (`render_rgbx`).
    fn word_channels(
        &self,
        part: usize,
        channels: &[u8],
        around: &Around<'_>,
    ) -> Result<Told, AskError> {
        let whites: &[&'static str] = if part == RGBWW {
            &["cold_white", "warm_white"]
        } else {
            &["white"]
        };
        let names = ["red", "green", "blue"].iter().chain(whites);
        let own = names
            .zip(channels)
            .map(|(name, channel)| (*name, Value::from(*channel)))
            .collect();
        let texts: Vec<String> = channels.iter().map(u8::to_string).collect();
        self.word(part, texts.join(","), around, own)
    }

    fn tell_brightness(
        &mut self,
        brightness: u8,
        color: Option<Color>,
        around: &Around<'_>,
    ) -> Result<Option<Told>, AskError> {
        let has = |part: usize| self.parts[part].told_on.is_some();
        let told = if has(BRIGHTNESS) {
            let scale = f64::from(self.brightness_scale);
            let value = (f64::from(brightness) / 255.0 * scale).round_ties_even();
            // Never 0, which would be off.
            let value = text::whole(value.clamp(1.0, scale)).unwrap_or(1);
            Some(self.word(BRIGHTNESS, value, around, Vec::new())?)
        } else if has(RGB) && !matches!(color, Some(Color::Rgb(_))) {
            let color = darker(self.state.rgb.unwrap_or([u8::MAX; 3]), brightness);
            Some(self.word_channels(RGB, &color, around)?)
        } else if has(RGBW) && !matches!(color, Some(Color::Rgbw(_))) {
            let color = darker(self.state.rgbw.unwrap_or([u8::MAX; 4]), brightness);
            Some(self.word_channels(RGBW, &color, around)?)
        } else if has(RGBWW) && !matches!(color, Some(Color::Rgbww(_))) {
            let color = darker(self.state.rgbww.unwrap_or([u8::MAX; 5]), brightness);
            Some(self.word_channels(RGBWW, &color, around)?)
        } else {
            None
        };
        if told.is_some() && self.parts[BRIGHTNESS].is_assumed {
            self.state.brightness = Some(brightness);
        }
        Ok(told)
    }

    pub(super) fn take_over(&mut self, before: &State) {
        super::take_over(&mut self.state, before, &self.can);
    }
}

/// `color` at `brightness`, without what is behind the point.
fn darker<const N: usize>(color: [u8; N], brightness: u8) -> [u8; N] {
    color.map(|channel| {
        let product = u16::from(channel) * u16::from(brightness) / 255;
        u8::try_from(product).unwrap_or(u8::MAX)
    })
}

/// Two numbers with a comma between them.
fn pair(numbers: [f64; 2]) -> String {
    numbers.map(text::float).join(",")
}

/// `N` whole numbers from 0 to 255 with commas between them.
fn numbers<const N: usize>(text: &str) -> Option<[u8; N]> {
    let numbers: Option<Vec<u8>> = text
        .split(',')
        .map(|part| u8::try_from(text::read_whole(part)?).ok())
        .collect();
    numbers?.try_into().ok()
}

/// Two numbers with a comma between them.
fn floats(text: &str) -> Option<[f64; 2]> {
    let (one, other) = text.split_once(',')?;
    let read = |part: &str| text::read_float(part).filter(|number| number.is_finite());
    Some([read(one)?, read(other)?])
}

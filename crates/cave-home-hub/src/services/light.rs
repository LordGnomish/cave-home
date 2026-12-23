// SPDX-License-Identifier: Apache-2.0
//! `light.turn_on`, `turn_off` and `toggle` (`components/light/__init__.py`).
//!
//! | what | fields |
//! |---|---|
//! | how bright, one of | `brightness` from 0 to 255, `brightness_pct`, or brighter and darker by `brightness_step`, `brightness_step_pct` |
//! | which colour, one of | `color_temp_kelvin`, `color_name`, `hs_color`, `rgb_color`, `rgbw_color`, `rgbww_color`, `xy_color`, `white` |
//! | and | `effect`, `flash` (`short` or `long`), `transition` in seconds |
//!
//! `turn_off` takes `transition` and `flash`. Home Assistant has `profile` as
//! well; this home has none.
//!
//! A light is asked for what it has said it can do and for nothing else. Its
//! colour is converted into one of the ways it knows, in the order of
//! `process_turn_on_params`, and what it cannot do is left out
//! (`filter_turn_on_params`). A light that does not say what it can do is asked
//! for the brightness and for no colour.
//!
//! On with a brightness of 0 is off.

use super::{Choose, Kind, Service, byte, transition};
use crate::Command;
use crate::color::{self, Whites};
use crate::command::{Color, Flash, TurnOff, TurnOn};
use crate::feature::light::{EFFECT, FLASH, TRANSITION};
use crate::service::{Entity, Field, Fields};
use serde_json::Value;
use std::num::NonZeroU8;

const LEVELS: [&str; 4] = [
    "brightness",
    "brightness_pct",
    "brightness_step",
    "brightness_step_pct",
];

const COLORS: [&str; 8] = [
    "color_temp_kelvin",
    "color_name",
    "hs_color",
    "rgb_color",
    "rgbw_color",
    "rgbww_color",
    "xy_color",
    "white",
];

/// What a light can be asked for when it goes on, and when it goes off.
const ON: &[&[&str]] = &[&LEVELS, &COLORS, &["effect"], OFF];
const OFF: &[&str] = &["flash", "transition"];

pub const LIGHT: Kind = Kind {
    domain: "light",
    features: |_| 0,
    services: &[
        Service {
            name: "turn_on",
            takes: ON,
            needs: &[],
            read: |fields| {
                let wanted = Wanted::read(fields)?;
                Ok(Box::new(move |light| Ok(wanted.on(light))))
            },
        },
        Service {
            name: "turn_off",
            takes: &[OFF],
            needs: &[],
            read: |fields| {
                let off = read_off(fields)?;
                Ok(Box::new(move |light| Ok(turn_off(off, light))))
            },
        },
        Service {
            name: "toggle",
            takes: ON,
            needs: &[],
            read: toggle,
        },
    ],
};

fn toggle(fields: Fields<'_>) -> Result<Choose, String> {
    let wanted = Wanted::read(fields)?;
    Ok(Box::new(move |light| {
        Ok(if light.is("on") {
            turn_off(wanted.off, light)
        } else {
            wanted.on(light)
        })
    }))
}

/// What a call wants of a light that goes on.
struct Wanted {
    level: Option<Level>,
    color: Option<Paint>,
    effect: Option<String>,
    /// That of a light that goes off instead.
    off: TurnOff,
}

/// How bright a light is to be.
#[derive(Clone, Copy)]
enum Level {
    To(u8),
    /// Brighter by so much of 255, or darker.
    By(f64),
    /// The same in percent.
    ByPercent(f64),
}

/// Which colour a light is to have.
#[derive(Clone, Copy)]
enum Paint {
    Color(Color),
    /// The white lamp alone, as bright as this or as the light is.
    White(Option<u8>),
}

impl Wanted {
    fn read(fields: Fields<'_>) -> Result<Self, String> {
        let effect = fields.get("effect").map(Field::text);
        Ok(Self {
            level: read_level(fields)?,
            color: read_color(fields)?,
            effect: effect.transpose()?,
            off: read_off(fields)?,
        })
    }

    /// What `light` is asked for: `process_turn_on_params` and
    /// `filter_turn_on_params`.
    fn on(&self, light: &Entity) -> Command {
        let modes = Modes::of(light);
        let is_now = light.number("brightness").map(byte);
        let level = self.level.map(|level| level.of(light, is_now));
        let (color, white) = match self.color {
            None => (None, None),
            Some(Paint::Color(color)) => {
                let level = level.or(is_now).unwrap_or(u8::MAX);
                (modes.convert(color, level, whites(light)), None)
            }
            // The brightness is that of the white then.
            Some(Paint::White(white)) if modes.has("white") => {
                let white = level.or(white).or(is_now);
                (Some(Color::White), Some(white))
            }
            Some(Paint::White(white)) => {
                if white.or(is_now) == Some(0) {
                    return turn_off(self.off, light);
                }
                (None, None)
            }
        };
        let level = white.unwrap_or(level);
        if level == Some(0) {
            return turn_off(self.off, light);
        }
        let can = light.features().unwrap_or(0);
        Command::TurnOn(TurnOn {
            brightness: level
                .and_then(NonZeroU8::new)
                .filter(|_| modes.is_dimmable()),
            color,
            effect: self.effect.clone().filter(|_| can & EFFECT != 0),
            transition: self.off.transition.filter(|_| can & TRANSITION != 0),
            flash: self.off.flash.filter(|_| can & FLASH != 0),
        })
    }
}

impl Level {
    /// The brightness of `light` then, which has `now`.
    fn of(self, light: &Entity, now: Option<u8>) -> u8 {
        let now = f64::from(now.filter(|_| light.is("on")).unwrap_or(0));
        let level = match self {
            Self::To(level) => return level,
            Self::By(step) => now + step,
            Self::ByPercent(step) => {
                let percent = (now / 255.0 * 100.0).round_ties_even();
                ((percent + step) / 100.0 * 255.0).round_ties_even()
            }
        };
        byte(level)
    }
}

/// `filter_turn_off_params`.
fn turn_off(off: TurnOff, light: &Entity) -> Command {
    let can = light.features().unwrap_or(0);
    Command::TurnOff(TurnOff {
        transition: off.transition.filter(|_| can & TRANSITION != 0),
        flash: off.flash.filter(|_| can & FLASH != 0),
    })
}

fn read_off(fields: Fields<'_>) -> Result<TurnOff, String> {
    let flash = fields
        .get("flash")
        .map(|field| match field.value().as_str() {
            Some("short") => Ok(Flash::Short),
            Some("long") => Ok(Flash::Long),
            _ => Err(field.takes("`short` or `long`")),
        });
    Ok(TurnOff {
        transition: fields.get("transition").map(transition).transpose()?,
        flash: flash.transpose()?,
    })
}

fn read_level(fields: Fields<'_>) -> Result<Option<Level>, String> {
    let Some(field) = fields.one_of(&LEVELS)? else {
        return Ok(None);
    };
    Ok(Some(match field.name() {
        "brightness" => Level::To(channel(field.whole()?)),
        "brightness_pct" => {
            let percent = field.number_in(0.0..=100.0)?;
            // As Python rounds: from the middle to the even neighbour.
            Level::To(byte((255.0 * percent / 100.0).round_ties_even()))
        }
        "brightness_step" => {
            let step = i16::try_from(field.whole()?.clamp(-255, 255));
            Level::By(step.unwrap_or_default().into())
        }
        _ => Level::ByPercent(field.number()?),
    }))
}

/// `whole`, or the nearest a channel of a lamp can be.
fn channel(whole: i64) -> u8 {
    u8::try_from(whole.clamp(0, 255)).unwrap_or(u8::MAX)
}

fn read_color(fields: Fields<'_>) -> Result<Option<Paint>, String> {
    let Some(field) = fields.one_of(&COLORS)? else {
        return Ok(None);
    };
    let of_255 = |field: Field<'_>| field.whole_in(0..=255).map(channel);
    let color = match field.name() {
        "color_temp_kelvin" => {
            let kelvin = field.whole()?;
            if kelvin < 0 {
                return Err(field.takes("no number below 0"));
            }
            Color::Kelvin(u32::try_from(kelvin).unwrap_or(u32::MAX).max(1))
        }
        "color_name" => {
            let wanted = field.text()?;
            let known = color::named(&wanted);
            if known.is_none() {
                fields.note(|| {
                    format!("there is no colour called `{wanted}`: the light is white instead")
                });
            }
            let (red, green, blue) = known.unwrap_or((255, 255, 255));
            Color::Rgb(red, green, blue)
        }
        "hs_color" => {
            let [hue, saturation] = field.numbers()?;
            Color::Hs(
                hue.number_in(0.0..=360.0)?,
                saturation.number_in(0.0..=100.0)?,
            )
        }
        "rgb_color" => {
            let [red, green, blue] = field.numbers()?;
            Color::Rgb(of_255(red)?, of_255(green)?, of_255(blue)?)
        }
        "rgbw_color" => {
            let [red, green, blue, white] = field.numbers()?;
            Color::Rgbw(of_255(red)?, of_255(green)?, of_255(blue)?, of_255(white)?)
        }
        "rgbww_color" => {
            let [red, green, blue, cold, warm] = field.numbers()?;
            let (red, green, blue) = (of_255(red)?, of_255(green)?, of_255(blue)?);
            Color::Rgbww(red, green, blue, of_255(cold)?, of_255(warm)?)
        }
        "xy_color" => {
            let [x, y] = field.numbers()?;
            Color::Xy(x.number_in(0.0..=1.0)?, y.number_in(0.0..=1.0)?)
        }
        _ => {
            let level = match field.value() {
                Value::Bool(true) => None,
                _ => Some(channel(field.whole()?)),
            };
            return Ok(Some(Paint::White(level)));
        }
    };
    Ok(Some(Paint::Color(color)))
}

/// The ways in which a light can be asked for a colour
/// (`supported_color_modes`).
struct Modes<'a>(Vec<&'a str>);

/// Those that are colours, and not only whites.
const COLORED: [&str; 5] = ["hs", "xy", "rgb", "rgbw", "rgbww"];

impl<'a> Modes<'a> {
    fn of(light: &'a Entity) -> Self {
        let said = light.state.attributes.get("supported_color_modes");
        let said = said.and_then(Value::as_array);
        Self(said.map_or_else(
            || vec!["brightness"],
            |modes| modes.iter().filter_map(Value::as_str).collect(),
        ))
    }

    fn has(&self, mode: &str) -> bool {
        self.0.contains(&mode)
    }

    fn has_colors(&self) -> bool {
        COLORED.iter().any(|mode| self.has(mode))
    }

    fn is_dimmable(&self) -> bool {
        let others = ["brightness", "color_temp", "white"];
        self.has_colors() || others.iter().any(|mode| self.has(mode))
    }

    /// Whether it can be told red, green and blue, with white lamps or without.
    fn has_rgb(&self) -> bool {
        self.has("rgb") || self.has("rgbw") || self.has("rgbww")
    }

    /// `color` in a way the light knows, `None` if it knows none that fits.
    /// `level` is how bright the light will be.
    fn convert(&self, color: Color, level: u8, whites: Whites) -> Option<Color> {
        match color {
            Color::Kelvin(_) if self.has("color_temp") => Some(color),
            Color::Kelvin(kelvin) if self.has("rgbww") => {
                let (red, green, blue, cold, warm) = color::kelvin_to_rgbww(kelvin, level, whites);
                Some(Color::Rgbww(red, green, blue, cold, warm))
            }
            Color::Kelvin(kelvin) => {
                let (hue, saturation) = color::kelvin_to_hs(kelvin);
                self.convert(Color::Hs(hue, saturation), level, whites)
            }
            Color::Hs(hue, saturation) => {
                let (red, green, blue) = color::hs_to_rgb(hue, saturation);
                if self.has("hs") {
                    Some(color)
                } else if self.has_rgb() {
                    self.with_rgb(red, green, blue, whites)
                } else {
                    let (x, y) = color::hs_to_xy(hue, saturation);
                    self.with_xy(x, y, whites)
                }
            }
            Color::Rgb(red, green, blue) => self.of_rgb(red, green, blue, whites),
            Color::Xy(x, y) => {
                let (red, green, blue) = color::xy_to_rgb(x, y);
                if self.has("xy") {
                    Some(color)
                } else if self.has("hs") {
                    let (hue, saturation) = color::xy_to_hs(x, y);
                    Some(Color::Hs(hue, saturation))
                } else if self.has_rgb() {
                    self.with_rgb(red, green, blue, whites)
                } else {
                    self.with_xy(x, y, whites)
                }
            }
            Color::Rgbw(..) if self.has("rgbw") => Some(color),
            Color::Rgbw(red, green, blue, white) => {
                let (red, green, blue) = color::rgbw_to_rgb(red, green, blue, white);
                self.of_rgb(red, green, blue, whites)
            }
            Color::Rgbww(..) if self.has("rgbww") => Some(color),
            Color::Rgbww(red, green, blue, cold, warm) => {
                let rgb = color::rgbww_to_rgb(red, green, blue, cold, warm, whites);
                self.of_rgb(rgb.0, rgb.1, rgb.2, whites)
            }
            Color::White => None,
        }
    }

    /// Red, green and blue, first as they are and then with white lamps.
    fn with_rgb(&self, red: u8, green: u8, blue: u8, whites: Whites) -> Option<Color> {
        if self.has("rgb") {
            Some(Color::Rgb(red, green, blue))
        } else if self.has("rgbw") {
            let (red, green, blue, white) = color::rgb_to_rgbw(red, green, blue);
            Some(Color::Rgbw(red, green, blue, white))
        } else if self.has("rgbww") {
            let (red, green, blue, cold, warm) = color::rgb_to_rgbww(red, green, blue, whites);
            Some(Color::Rgbww(red, green, blue, cold, warm))
        } else {
            None
        }
    }

    /// Red, green and blue in the first way there is.
    fn of_rgb(&self, red: u8, green: u8, blue: u8, whites: Whites) -> Option<Color> {
        self.with_rgb(red, green, blue, whites).or_else(|| {
            if self.has("hs") {
                let (hue, saturation) = color::rgb_to_hs(red, green, blue);
                return Some(Color::Hs(hue, saturation));
            }
            let (x, y) = color::rgb_to_xy(red, green, blue);
            self.with_xy(x, y, whites)
        })
    }

    /// A point of the colour space, or at least the white that is next to it
    /// among those the light can show.
    fn with_xy(&self, x: f64, y: f64, whites: Whites) -> Option<Color> {
        if self.has("xy") {
            return Some(Color::Xy(x, y));
        }
        let kelvin = color::xy_to_kelvin(x, y);
        let kelvin = kelvin.min(whites.coldest).max(whites.warmest);
        self.has("color_temp").then_some(Color::Kelvin(kelvin))
    }
}

/// The whites `light` can show.
fn whites(light: &Entity) -> Whites {
    let kelvin = |name| {
        light
            .number(name)
            .map(color::whole)
            .filter(|kelvin| *kelvin > 0)
    };
    let usual = Whites::default();
    Whites {
        warmest: kelvin("min_color_temp_kelvin").unwrap_or(usual.warmest),
        coldest: kelvin("max_color_temp_kelvin").unwrap_or(usual.coldest),
    }
}

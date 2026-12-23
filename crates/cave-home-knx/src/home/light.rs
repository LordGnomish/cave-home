// SPDX-License-Identifier: Apache-2.0
//! Lamps.
//!
//! What a lamp shows and is told is as in Home Assistant
//! (`components/knx/light.py`, release 2026.5.2), with these differences:
//!
//! - A dimmer without a group for its state is on when it was told a brightness.
//!   There it stays off in the home and burns in the room.
//! - A lamp that is off is also switched on with a color or a white, if there is
//!   no brightness in what it is told. There some lamps change their color and
//!   stay dark.
//! - A lamp with colors and whites shows the one that was chosen last by
//!   anybody, and not only by the hub.

use super::color::{Paint, Shade, Whites};
use super::point::{Heard, Point, Say, bit, byte, say_bit, say_byte};
use super::thing::{Answer, Refusal, Thing, Wish, attributes, on_or_off};
use crate::installation::{Light, Sync};
use crate::{GroupAddress, GroupTelegram};
use cave_home_hub::Attributes;
use cave_home_hub::command::Color;
use serde_json::{Value, json};
use tokio::time::Instant;

pub struct Lamp {
    switch: Point<bool>,
    /// From 0 to 255.
    brightness: Point<u8>,
    whites: Option<Whites>,
    paint: Option<Paint>,
    /// Whether a white was chosen last, and not a color.
    is_white: bool,
}

impl Lamp {
    pub fn new(light: Light) -> Self {
        let Light {
            address,
            state,
            brightness,
            brightness_state,
            white,
            colors,
        } = light;
        Self {
            switch: Point::new(address, state, bit),
            brightness: Point::new(brightness, brightness_state, byte),
            is_white: white.is_some(),
            whites: white.map(Whites::new),
            paint: colors.map(Paint::new),
        }
    }

    /// The groups that tell how it is.
    fn states(&self) -> impl Iterator<Item = GroupAddress> + '_ {
        let paint = self.paint.iter().flat_map(Paint::states);
        let white = self.whites.as_ref().and_then(Whites::state);
        let plain = self.switch.state().into_iter();
        plain
            .chain(self.brightness.state())
            .chain(white)
            .chain(paint)
    }

    /// Its colors, if that is what it shows.
    fn paint(&self) -> Option<&Paint> {
        self.paint.as_ref().filter(|_| !self.is_white)
    }

    fn is_on(&self) -> Option<bool> {
        let of_dimmers = || self.paint.as_ref().and_then(Paint::is_on);
        self.switch.value.or_else(of_dimmers)
    }

    fn turn(&self, is_on: bool) -> Answer {
        if let Some(to) = self.switch.target() {
            return Ok(vec![Say::write(to, say_bit(is_on))]);
        }
        let each = self.paint.as_ref().and_then(|paint| paint.turn(is_on));
        each.ok_or(Refusal::NotSupported)
    }

    fn say_brightness(&self, brightness: u8) -> Option<Say> {
        let to = self.brightness.target()?;
        Some(Say::write(to, say_byte(brightness)))
    }

    fn turn_on(&self, brightness: Option<u8>, color: Option<Color>) -> Answer {
        let own_brightness = brightness.and_then(|brightness| self.say_brightness(brightness));
        let Some(color) = color else {
            // The brightness alone: a dimmer goes on with it.
            if let Some(say) = own_brightness {
                return Ok(vec![say]);
            }
            let in_color = brightness
                .and_then(|brightness| self.paint()?.dim(brightness))
                .filter(|_| self.brightness.target().is_none());
            return in_color.map_or_else(|| self.turn(true), Ok);
        };
        let has_brightness = self.brightness.target().is_some();
        // Whether the lamp goes on with what it is told.
        let mut goes_on = own_brightness.is_some();
        let mut say = if let Color::Kelvin(kelvin) = color {
            let say = self.whites.as_ref().and_then(|whites| whites.say(kelvin));
            vec![say.ok_or(Refusal::NotSupported)?]
        } else {
            let paint = self.paint.as_ref().ok_or(Refusal::NotSupported)?;
            goes_on |= !has_brightness && (paint.mode() != "xy" || brightness.is_some());
            let say = paint.say(color, brightness, has_brightness);
            say.ok_or(Refusal::NotSupported)?
        };
        say.extend(own_brightness);
        if !goes_on && self.is_on() != Some(true) {
            say.extend(self.switch.target().map(|to| Say::write(to, say_bit(true))));
        }
        Ok(say)
    }
}

impl Thing for Lamp {
    fn groups(&self) -> Vec<GroupAddress> {
        let plain = self.switch.groups().chain(self.brightness.groups());
        let whites = self.whites.iter().flat_map(Whites::groups);
        let paint = self.paint.iter().flat_map(Paint::groups);
        plain.chain(whites).chain(paint).collect()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        self.states().map(|state| (state, Sync::DEFAULT)).collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, _is_own: bool, now: Instant) -> Heard {
        let mut heard = self.switch.hear(telegram);
        let brightness = self.brightness.hear(telegram);
        // What a lamp without a group for its state is told makes it on or off.
        let mut told = self.brightness.value.filter(|_| brightness.news());
        heard = heard.and(brightness);
        if let Some(whites) = &mut self.whites {
            let news = whites.hear(telegram);
            self.is_white |= news.is_chosen;
            heard = heard.and(news.heard);
        }
        if let Some(paint) = &mut self.paint {
            let news = paint.hear(telegram, now);
            self.is_white &= !news.is_chosen;
            if news.heard.news() && !self.brightness.is_there() {
                told = paint.brightness();
            }
            heard = heard.and(news.heard);
        }
        if let (Some(told), true, None) = (told, self.switch.is_there(), self.switch.state()) {
            self.switch.value = Some(told > 0);
        }
        // On and off changes the brightness, and the other way round.
        if !heard.check.is_empty() {
            heard.check.clear();
            heard.check.extend(self.states());
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        let has_brightness = self.brightness.is_there();
        let white = self.whites.as_ref().map(|_| "color_temp");
        let paint = self.paint.as_ref().map(Paint::mode);
        let mut modes: Vec<&str> = white.into_iter().chain(paint).collect();
        let is_plain = modes.is_empty();
        if is_plain {
            modes.push(if has_brightness {
                "brightness"
            } else {
                "onoff"
            });
        }
        let can_dim = !is_plain || has_brightness;
        let mode = self.paint().map_or(modes[0], Paint::mode);

        let is_on = self.is_on() == Some(true);
        let brightness = if has_brightness {
            self.brightness.value
        } else {
            self.paint().and_then(Paint::brightness)
        };
        let whites = self.whites.as_ref();
        let kelvin = whites.and_then(Whites::kelvin);
        let kelvin = kelvin.filter(|_| is_on && self.is_white);
        let shade = self.paint().map_or_else(
            || kelvin.map(Shade::of_white),
            |paint| paint.shade(has_brightness),
        );
        let shade = shade.filter(|_| is_on);
        let color = |value: Option<Value>| (!is_plain).then(|| value.unwrap_or(Value::Null));
        let has_white = self.paint.as_ref().is_some_and(Paint::has_white);
        let attributes = attributes([
            ("supported_color_modes", Some(json!(modes))),
            ("color_mode", Some(json!(is_on.then_some(mode)))),
            (
                "brightness",
                can_dim.then(|| Value::from(brightness.filter(|_| is_on))),
            ),
            (
                "min_color_temp_kelvin",
                whites.map(|whites| json!(whites.least)),
            ),
            (
                "max_color_temp_kelvin",
                whites.map(|whites| json!(whites.most)),
            ),
            ("color_temp_kelvin", whites.map(|_| json!(kelvin))),
            ("hs_color", color(shade.map(|shade| json!(shade.hs)))),
            ("rgb_color", color(shade.map(|shade| json!(shade.rgb)))),
            ("xy_color", color(shade.map(|shade| json!(shade.xy)))),
            (
                "rgbw_color",
                has_white.then(|| json!(shade.and_then(|shade| shade.rgbw))),
            ),
        ]);
        (self.is_on().map(on_or_off), attributes)
    }

    fn wish(&mut self, wish: &Wish, _now: Instant) -> Answer {
        match wish {
            Wish::On { brightness, color } => {
                self.turn_on(brightness.map(std::num::NonZeroU8::get), *color)
            }
            Wish::Off => self.turn(false),
            _ => Err(Refusal::NotSupported),
        }
    }

    fn next_at(&self, _now: Instant) -> Option<Instant> {
        self.paint.as_ref().and_then(Paint::next_at)
    }

    fn due(&mut self, _now: Instant) -> Vec<Say> {
        if let Some(paint) = &mut self.paint {
            paint.is_told();
        }
        Vec::new()
    }

    fn forget(&mut self) {
        self.switch.value = None;
        self.brightness.value = None;
        if let Some(whites) = &mut self.whites {
            whites.forget();
        }
        if let Some(paint) = &mut self.paint {
            paint.forget();
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Lamps.
//!
//! What a lamp shows and is told is as in Home Assistant
//! (`components/knx/light.py`, release 2026.5.2), with one difference: a dimmer
//! without a group for its state is on when it was told a brightness. There it
//! stays off in the home and burns in the room.

use super::point::{Heard, Point, Say, bit, byte, say_bit, say_byte};
use super::thing::{Answer, Refusal, Thing, Wish, attributes, on_or_off};
use crate::installation::{Light, Sync};
use crate::{GroupAddress, GroupTelegram};
use cave_home_hub::Attributes;
use serde_json::{Value, json};
use tokio::time::Instant;

pub struct Lamp {
    switch: Point<bool>,
    /// From 0 to 255.
    brightness: Point<u8>,
}

impl Lamp {
    pub fn new(light: Light) -> Self {
        let Light {
            address,
            state,
            brightness,
            brightness_state,
        } = light;
        Self {
            switch: Point::new(address, state, bit),
            brightness: Point::new(brightness, brightness_state, byte),
        }
    }
}

impl Thing for Lamp {
    fn groups(&self) -> Vec<GroupAddress> {
        self.switch
            .groups()
            .chain(self.brightness.groups())
            .collect()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        let switch = self.switch.question(Sync::DEFAULT);
        let brightness = self.brightness.question(Sync::DEFAULT);
        switch.into_iter().chain(brightness).collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, _is_own: bool, _now: Instant) -> Heard {
        let switch = self.switch.hear(telegram);
        let brightness = self.brightness.hear(telegram);
        if brightness.news() && self.switch.state().is_none() {
            self.switch.value = self.brightness.value.map(|brightness| brightness > 0);
        }
        let mut heard = switch.and(brightness);
        // On and off changes the brightness, and the other way round.
        if !heard.check.is_empty() {
            heard.check.clear();
            heard.check.extend(self.switch.state());
            heard.check.extend(self.brightness.state());
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        let can_dim = self.brightness.is_there();
        let mode = if can_dim { "brightness" } else { "onoff" };
        let is_on = self.switch.value == Some(true);
        let brightness = self.brightness.value.filter(|_| is_on);
        let attributes = attributes([
            ("supported_color_modes", Some(json!([mode]))),
            ("color_mode", Some(json!(is_on.then_some(mode)))),
            ("brightness", can_dim.then(|| Value::from(brightness))),
        ]);
        (self.switch.value.map(on_or_off), attributes)
    }

    fn wish(&mut self, wish: &Wish, _now: Instant) -> Answer {
        let switch = |is_on| {
            let to = self.switch.target().ok_or(Refusal::NotSupported)?;
            Ok(vec![Say::write(to, say_bit(is_on))])
        };
        match wish {
            // The brightness alone: a dimmer goes on with it.
            Wish::On {
                brightness: Some(brightness),
            } => match self.brightness.target() {
                Some(to) => Ok(vec![Say::write(to, say_byte(brightness.get()))]),
                None => switch(true),
            },
            Wish::On { brightness: None } => switch(true),
            Wish::Off => switch(false),
            _ => Err(Refusal::NotSupported),
        }
    }

    fn forget(&mut self) {
        self.switch.value = None;
        self.brightness.value = None;
    }
}

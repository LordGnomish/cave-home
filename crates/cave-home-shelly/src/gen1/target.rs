// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device of the first generation, as paths with
//! parameters (`components/shelly/{light,switch,cover,climate}.py`, release
//! 2026.5.2).

use crate::orders::{Color, Glow, NotDone, Order, Setting, Wish};
use crate::thing::{fields, percent};
use crate::value::whole;
use serde_json::{Value, json};

/// The part of a device a wish goes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// The block, `relay_0` say.
    pub block: String,
    /// The path without the first `/`: `relay/0`.
    pub path: String,
    pub kind: Kind,
}

/// What it is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Relay,
    Light(Lamp),
    Blind {
        has_position: bool,
    },
    Thermostat {
        /// How warm it was to be before it was switched off.
        last: f64,
        presets: Vec<String>,
        is_fahrenheit: bool,
    },
    /// The valve of the thermostat itself.
    Valve,
}

/// What a light can do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lamp {
    pub has_gain: bool,
    pub has_brightness: bool,
    pub has_transition: bool,
    /// Whether it has colours, and a white next to them.
    pub has_colors: bool,
    pub has_white: bool,
    /// The warmest and the coldest white.
    pub whites: Option<(u32, u32)>,
    pub effects: Option<&'static [&'static str]>,
    /// Whether it has to be told to change between white and colours, and
    /// which of the two it is in.
    pub mode: Option<&'static str>,
}

/// The longest transition a device knows, in seconds
/// (`BLOCK_MAX_TRANSITION_TIME_MS`).
const LONGEST: f64 = 5.0;

/// As warm as a thermostat is when it is off, and as warm as it gets
/// (`SHTRV_01_TEMPERATURE_SETTINGS`).
pub const COLDEST: f64 = 4.0;
pub const WARMEST: f64 = 31.0;
const RANGE: std::ops::RangeInclusive<f64> = COLDEST..=WARMEST;

impl Target {
    /// What the device is asked for so that it is as `wish` says.
    pub fn orders(&self, wish: &Wish) -> Result<Vec<Order>, NotDone> {
        let (params, sets) = match &self.kind {
            Kind::Relay => match wish {
                Wish::On(_) => (json!({"turn": "on"}), vec!["on"]),
                Wish::Off { .. } => (json!({"turn": "off"}), vec!["on"]),
                _ => return Err(NotDone::CannotDoThat),
            },
            Kind::Light(lamp) => lamp.told(wish)?,
            Kind::Blind { has_position } => match wish {
                Wish::Open => (json!({"go": "open"}), vec!["position"]),
                Wish::Close => (json!({"go": "close"}), vec!["position"]),
                Wish::Stop => (json!({"go": "stop"}), vec!["position"]),
                Wish::Position(position) if *has_position => {
                    let params = json!({"go": "to_pos", "roller_pos": position});
                    (params, vec!["position"])
                }
                _ => return Err(NotDone::CannotDoThat),
            },
            Kind::Thermostat {
                last,
                presets,
                is_fahrenheit,
            } => {
                let warm = |degrees: f64| {
                    let degrees = if *is_fahrenheit {
                        degrees.mul_add(1.8, 32.0)
                    } else {
                        degrees
                    };
                    (
                        json!({"target_t_enabled": 1, "target_t": degrees}),
                        vec!["warmth"],
                    )
                };
                match wish {
                    Wish::Set(Setting::Temperature(degrees)) if RANGE.contains(degrees) => {
                        warm(*degrees)
                    }
                    Wish::Set(Setting::HvacMode(mode)) if mode == "off" => warm(COLDEST),
                    Wish::Set(Setting::HvacMode(mode)) if mode == "heat" => warm(*last),
                    Wish::Set(Setting::PresetMode(name)) => {
                        let place = presets.iter().position(|preset| preset == name);
                        match place.ok_or(NotDone::CannotDoThat)? {
                            0 => (json!({"schedule": 0}), vec!["preset"]),
                            place => {
                                let params = json!({"schedule": 1, "schedule_profile": place});
                                (params, vec!["preset"])
                            }
                        }
                    }
                    _ => return Err(NotDone::CannotDoThat),
                }
            }
            Kind::Valve => match wish {
                Wish::Set(Setting::Number(position)) if (0.0..=100.0).contains(position) => {
                    (json!({"pos": whole(*position)}), vec!["valve"])
                }
                _ => return Err(NotDone::CannotDoThat),
            },
        };
        Ok(vec![Order {
            to: self.path.clone(),
            params: fields(params),
            part: self.block.clone(),
            sets,
        }])
    }
}

impl Lamp {
    fn told(&self, wish: &Wish) -> Result<(Value, Vec<&'static str>), NotDone> {
        match wish {
            Wish::On(glow) => self.on(glow),
            Wish::Off { transition } => {
                let mut params = json!({"turn": "off"});
                self.with_transition(&mut params, *transition);
                Ok((params, vec!["on"]))
            }
            _ => Err(NotDone::CannotDoThat),
        }
    }

    fn on(&self, glow: &Glow) -> Result<(Value, Vec<&'static str>), NotDone> {
        let mut params = json!({"turn": "on"});
        let mut sets = vec!["on"];
        self.with_transition(&mut params, glow.transition);
        if let Some(brightness) = glow.brightness {
            for (name, has_it) in [("gain", self.has_gain), ("brightness", self.has_brightness)] {
                if has_it {
                    params[name] = json!(percent(brightness));
                }
            }
            sets.push("brightness");
        }
        let mut mode = None;
        if let Some(color) = glow.color {
            sets.push("color");
            match (color, self.whites) {
                (Color::Kelvin(kelvin), Some((warmest, coldest))) => {
                    params["temp"] = json!(kelvin.clamp(warmest, coldest));
                    mode = Some("white");
                }
                (Color::Rgb(rgb), _) if self.has_colors && !self.has_white => {
                    with_color(&mut params, rgb);
                    mode = Some("color");
                }
                (Color::Rgbw([red, green, blue, white]), _) if self.has_white => {
                    with_color(&mut params, [red, green, blue]);
                    params["white"] = json!(white);
                    mode = Some("color");
                }
                _ => return Err(NotDone::CannotDoThat),
            }
        }
        if let Some(name) = &glow.effect {
            let effects = self.effects.ok_or(NotDone::CannotDoThat)?;
            let place = effects.iter().position(|effect| effect == name);
            params["effect"] = json!(place.ok_or(NotDone::CannotDoThat)?);
            sets.push("effect");
            mode = mode.or(Some("color"));
        }
        if let Some(mode) = mode.filter(|mode| self.mode.is_some_and(|now| now != *mode)) {
            params["mode"] = json!(mode);
        }
        Ok((params, sets))
    }

    fn with_transition(&self, params: &mut Value, seconds: Option<f64>) {
        if let Some(seconds) = seconds.filter(|_| self.has_transition) {
            let milliseconds = seconds.clamp(0.0, LONGEST) * 1000.0;
            params["transition"] = json!(whole(milliseconds));
        }
    }
}

fn with_color(params: &mut Value, rgb: [u8; 3]) {
    for (name, part) in ["red", "green", "blue"].into_iter().zip(rgb) {
        params[name] = json!(part);
    }
}

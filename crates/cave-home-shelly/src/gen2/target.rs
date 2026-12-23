// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device of the second generation or later, as calls
//! of its methods (`components/shelly/{light,switch,cover,climate,number,select,text}.py`, release
//! 2026.5.2).

use crate::orders::{Color, Glow, NotDone, Order, Setting, Wish};
use crate::thing::{fields, percent};
use serde_json::{Value, json};
use std::ops::RangeInclusive;

/// The part of a device a wish goes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// The component, `switch:0` say.
    pub key: String,
    pub id: u64,
    pub kind: Kind,
}

/// What it is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// It goes on and off.
    Relay,
    /// A light, with the name of its method, and whether it has to be told to
    /// change between white and colours.
    Light {
        method: &'static str,
        has_modes: bool,
    },
    Cover {
        has_position: bool,
        has_slats: bool,
    },
    /// The thermostat of a display on the wall, which heats or cools.
    Thermostat {
        mode: &'static str,
    },
    /// The valve of a radiator behind a gateway.
    Valve,
    /// What a household has made: yes or no, a number, a choice, a text.
    Boolean,
    Number {
        least: f64,
        most: f64,
    },
    /// The names to choose from, and what the device calls them.
    Choice(Vec<(String, String)>),
    Text,
}

/// The shortest transition a device knows, in seconds
/// (`RPC_MIN_TRANSITION_TIME_SEC`).
const SHORTEST: f64 = 0.5;

/// How warm it can be told to be by a thermostat on the wall, and by a valve
/// (`RPC_THERMOSTAT_SETTINGS`, `BLU_TRV_TEMPERATURE_SETTINGS`).
pub const WALL: RangeInclusive<f64> = 5.0..=35.0;
pub const VALVE: RangeInclusive<f64> = 4.0..=30.0;

impl Target {
    /// What the device is asked for so that it is as `wish` says.
    pub fn orders(&self, wish: &Wish) -> Result<Vec<Order>, NotDone> {
        let order = match &self.kind {
            Kind::Relay => self.set("Switch.Set", json!({"on": is_on(wish)?}), &["on"]),
            Kind::Boolean => self.set("Boolean.Set", json!({"value": is_on(wish)?}), &["on"]),
            Kind::Light { method, has_modes } => self.light(method, *has_modes, wish)?,
            Kind::Cover {
                has_position,
                has_slats,
            } => self.cover(*has_position, *has_slats, wish)?,
            Kind::Thermostat { mode } => {
                let (config, sets) = match wish {
                    Wish::Set(Setting::Temperature(degrees)) if WALL.contains(degrees) => {
                        (json!({"target_C": degrees}), "warmth")
                    }
                    Wish::Set(Setting::HvacMode(wanted)) if wanted == mode => {
                        (json!({"enable": true}), "on")
                    }
                    Wish::Set(Setting::HvacMode(wanted)) if wanted == "off" => {
                        (json!({"enable": false}), "on")
                    }
                    _ => return Err(NotDone::CannotDoThat),
                };
                let mut config = config;
                config["id"] = json!(self.id);
                self.set("Thermostat.SetConfig", json!({"config": config}), &[sets])
            }
            Kind::Valve => match wish {
                Wish::Set(Setting::Temperature(degrees)) if VALVE.contains(degrees) => {
                    let params = json!({
                        "method": "Trv.SetTarget", "params": {"id": 0, "target_C": degrees},
                    });
                    self.set("BluTRV.Call", params, &["warmth"])
                }
                // It is never off.
                Wish::Set(Setting::HvacMode(mode)) if mode == "heat" => return Ok(Vec::new()),
                _ => return Err(NotDone::CannotDoThat),
            },
            Kind::Number { least, most } => match wish {
                Wish::Set(Setting::Number(number)) if (*least..=*most).contains(number) => {
                    self.set("Number.Set", json!({"value": number}), &["value"])
                }
                _ => return Err(NotDone::CannotDoThat),
            },
            Kind::Choice(options) => match wish {
                Wish::Set(Setting::Option(name)) => {
                    let option = options.iter().find(|(title, _)| title == name);
                    let (_, option) = option.ok_or(NotDone::CannotDoThat)?;
                    self.set("Enum.Set", json!({"value": option}), &["value"])
                }
                _ => return Err(NotDone::CannotDoThat),
            },
            Kind::Text => match wish {
                Wish::Set(Setting::Text(text)) => {
                    self.set("Text.Set", json!({"value": text}), &["value"])
                }
                _ => return Err(NotDone::CannotDoThat),
            },
        };
        Ok(vec![order])
    }

    fn set(&self, method: &str, params: Value, sets: &[&'static str]) -> Order {
        let mut params = fields(params);
        if !params.contains_key("config") {
            params.insert("id".to_owned(), json!(self.id));
        }
        Order {
            to: method.to_owned(),
            params,
            part: self.key.clone(),
            sets: sets.to_vec(),
        }
    }

    fn light(&self, method: &str, has_modes: bool, wish: &Wish) -> Result<Order, NotDone> {
        let glow = match wish {
            Wish::On(glow) => glow,
            Wish::Off { transition } => {
                let mut params = json!({"on": false});
                with_transition(&mut params, *transition);
                return Ok(self.set(method, params, &["on"]));
            }
            _ => return Err(NotDone::CannotDoThat),
        };
        let Glow {
            brightness,
            color,
            effect,
            transition,
        } = glow;
        if effect.is_some() {
            return Err(NotDone::CannotDoThat);
        }
        let mut params = json!({"on": true});
        let mut sets = vec!["on"];
        if let Some(brightness) = brightness {
            params["brightness"] = json!(percent(*brightness));
            sets.push("brightness");
        }
        if let Some(color) = color {
            sets.push("color");
            let mode = match (color, method) {
                (Color::Kelvin(kelvin), "CCT.Set" | "RGBCCT.Set") => {
                    params["ct"] = json!(kelvin);
                    "cct"
                }
                (Color::Rgb(rgb), "RGB.Set" | "RGBCCT.Set") => {
                    params["rgb"] = json!(rgb);
                    "rgb"
                }
                (Color::Rgbw([red, green, blue, white]), "RGBW.Set") => {
                    params["rgb"] = json!([red, green, blue]);
                    params["white"] = json!(white);
                    "rgb"
                }
                _ => return Err(NotDone::CannotDoThat),
            };
            if has_modes {
                params["mode"] = json!(mode);
            }
        }
        with_transition(&mut params, *transition);
        Ok(self.set(method, params, &sets))
    }

    fn cover(&self, has_position: bool, has_slats: bool, wish: &Wish) -> Result<Order, NotDone> {
        let go =
            |params: Value, sets: &'static str| Ok(self.set("Cover.GoToPosition", params, &[sets]));
        let slats = |position: u8| go(json!({"slat_pos": position}), "tilt");
        let all = ["position", "tilt"];
        match wish {
            Wish::Open => Ok(self.set("Cover.Open", json!({}), &all)),
            Wish::Close => Ok(self.set("Cover.Close", json!({}), &all)),
            Wish::Stop => Ok(self.set("Cover.Stop", json!({}), &all)),
            Wish::StopTilt if has_slats => Ok(self.set("Cover.Stop", json!({}), &all)),
            Wish::Position(position) if has_position => go(json!({"pos": position}), "position"),
            Wish::OpenTilt if has_slats => slats(100),
            Wish::CloseTilt if has_slats => slats(0),
            Wish::Tilt(position) if has_slats => slats(*position),
            _ => Err(NotDone::CannotDoThat),
        }
    }
}

/// Whether `wish` is on or off, for what knows nothing else.
const fn is_on(wish: &Wish) -> Result<bool, NotDone> {
    match wish {
        Wish::On(_) => Ok(true),
        Wish::Off { .. } => Ok(false),
        _ => Err(NotDone::CannotDoThat),
    }
}

fn with_transition(params: &mut Value, seconds: Option<f64>) {
    if let Some(seconds) = seconds {
        params["transition_duration"] = json!(seconds.max(SHORTEST));
    }
}

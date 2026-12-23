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
    /// A button that a household has made.
    Button,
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
            Kind::Button => match wish {
                Wish::Press => self.set("Button.Trigger", json!({"event": "single_push"}), &[]),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What `kind` is asked for `wish`: the method and the parameters. Nothing
    /// if it does nothing, `None` if it cannot do it.
    fn asked(kind: &Kind, wish: &Wish) -> Option<Vec<(String, Value)>> {
        let target = Target {
            key: "one:3".to_owned(),
            id: 3,
            kind: kind.clone(),
        };
        let orders = target.orders(wish).ok()?.into_iter();
        let orders = orders.map(|order| {
            assert_eq!(order.part, "one:3");
            (order.to, Value::Object(order.params))
        });
        Some(orders.collect())
    }

    /// The wishes `kind` can do, by their numbers, and what it is asked for.
    fn can(kind: &Kind) -> Vec<(usize, String, Value)> {
        let mode = |mode: &str| Wish::Set(Setting::HvacMode(mode.to_owned()));
        let wishes = [
            Wish::On(Glow::default()),
            Wish::Off { transition: None },
            Wish::Open,
            Wish::Close,
            Wish::Stop,
            Wish::Position(30),
            Wish::OpenTilt,
            Wish::CloseTilt,
            Wish::StopTilt,
            Wish::Tilt(20),
            Wish::Set(Setting::Temperature(20.5)),
            mode("heat"),
            mode("cool"),
            mode("off"),
            Wish::Set(Setting::PresetMode("none".to_owned())),
            Wish::Set(Setting::Number(12.5)),
            Wish::Set(Setting::Option("Two".to_owned())),
            Wish::Set(Setting::Text("a".to_owned())),
            Wish::Press,
        ];
        let mut can = Vec::new();
        for (place, wish) in wishes.iter().enumerate() {
            for (method, params) in asked(kind, wish).unwrap_or_default() {
                can.push((place, method, params));
            }
        }
        can
    }

    /// The same with the method in short.
    fn told(place: usize, method: &str, params: Value) -> (usize, String, Value) {
        (place, method.to_owned(), params)
    }

    #[test]
    fn each_kind_does_what_it_can_and_nothing_else() {
        assert_eq!(
            can(&Kind::Relay),
            [
                told(0, "Switch.Set", json!({"id": 3, "on": true})),
                told(1, "Switch.Set", json!({"id": 3, "on": false})),
            ]
        );
        assert_eq!(
            can(&Kind::Boolean),
            [
                told(0, "Boolean.Set", json!({"id": 3, "value": true})),
                told(1, "Boolean.Set", json!({"id": 3, "value": false})),
            ]
        );
        let light = Kind::Light {
            method: "Light.Set",
            has_modes: false,
        };
        assert_eq!(
            can(&light),
            [
                told(0, "Light.Set", json!({"id": 3, "on": true})),
                told(1, "Light.Set", json!({"id": 3, "on": false})),
            ]
        );
        let go = |place, params| told(place, "Cover.GoToPosition", params);
        let position = go(5, json!({"id": 3, "pos": 30}));
        let slats = [
            go(6, json!({"id": 3, "slat_pos": 100})),
            go(7, json!({"id": 3, "slat_pos": 0})),
            told(8, "Cover.Stop", json!({"id": 3})),
            go(9, json!({"id": 3, "slat_pos": 20})),
        ];
        for (has_position, has_slats) in [(false, false), (true, false), (true, true)] {
            let mut moves = vec![
                told(2, "Cover.Open", json!({"id": 3})),
                told(3, "Cover.Close", json!({"id": 3})),
                told(4, "Cover.Stop", json!({"id": 3})),
            ];
            moves.extend(has_position.then(|| position.clone()));
            moves.extend(slats.iter().filter(|_| has_slats).cloned());
            let kind = Kind::Cover {
                has_position,
                has_slats,
            };
            assert_eq!(can(&kind), moves);
        }
    }

    #[test]
    fn settings_go_to_what_has_them() {
        let config = |place, name: &str, value: Value| {
            let params = json!({"config": {"id": 3, name: value}});
            told(place, "Thermostat.SetConfig", params)
        };
        for (mode, place) in [("heat", 11), ("cool", 12)] {
            assert_eq!(
                can(&Kind::Thermostat { mode }),
                [
                    config(10, "target_C", json!(20.5)),
                    config(place, "enable", json!(true)),
                    config(13, "enable", json!(false)),
                ]
            );
        }
        let params =
            json!({"id": 3, "method": "Trv.SetTarget", "params": {"id": 0, "target_C": 20.5}});
        assert_eq!(can(&Kind::Valve), [told(10, "BluTRV.Call", params)]);
        // It is always heating.
        let heat = Wish::Set(Setting::HvacMode("heat".to_owned()));
        assert_eq!(asked(&Kind::Valve, &heat), Some(Vec::new()));
        let off = Wish::Set(Setting::HvacMode("off".to_owned()));
        assert_eq!(asked(&Kind::Valve, &off), None);
        let number = Kind::Number {
            least: 0.0,
            most: 20.0,
        };
        let value = |value: Value| json!({"id": 3, "value": value});
        assert_eq!(can(&number), [told(15, "Number.Set", value(json!(12.5)))]);
        let names = [("One", "a"), ("Two", "b")];
        let names = names.map(|(name, own)| (name.to_owned(), own.to_owned()));
        let choice = Kind::Choice(names.to_vec());
        assert_eq!(can(&choice), [told(16, "Enum.Set", value(json!("b")))]);
        let press = json!({"id": 3, "event": "single_push"});
        assert_eq!(can(&Kind::Button), [told(18, "Button.Trigger", press)]);
        assert_eq!(can(&Kind::Text), [told(17, "Text.Set", value(json!("a")))]);
        let (warm, count) = (Setting::Temperature, Setting::Number);
        for (kind, setting) in [
            (Kind::Thermostat { mode: "heat" }, warm(4.9)),
            (Kind::Thermostat { mode: "heat" }, warm(35.1)),
            (Kind::Valve, warm(3.9)),
            (Kind::Valve, warm(30.1)),
            (number.clone(), count(-0.1)),
            (number, count(20.1)),
            (choice, Setting::Option("Three".to_owned())),
        ] {
            assert_eq!(
                asked(&kind, &Wish::Set(setting.clone())),
                None,
                "{setting:?}"
            );
        }
    }

    #[test]
    fn a_light_is_told_the_colours_it_has() {
        let (kelvin, rgb) = (Color::Kelvin(3000), Color::Rgb([1, 2, 3]));
        let rgbw = Color::Rgbw([1, 2, 3, 4]);
        for (method, color, params) in [
            ("CCT.Set", kelvin, Some(json!({"ct": 3000}))),
            ("CCT.Set", rgb, None),
            ("RGB.Set", rgb, Some(json!({"rgb": [1, 2, 3]}))),
            ("RGB.Set", kelvin, None),
            ("RGB.Set", rgbw, None),
            (
                "RGBW.Set",
                rgbw,
                Some(json!({"rgb": [1, 2, 3], "white": 4})),
            ),
            ("RGBW.Set", rgb, None),
            (
                "RGBCCT.Set",
                kelvin,
                Some(json!({"ct": 3000, "mode": "cct"})),
            ),
            (
                "RGBCCT.Set",
                rgb,
                Some(json!({"rgb": [1, 2, 3], "mode": "rgb"})),
            ),
            ("Light.Set", kelvin, None),
        ] {
            let kind = Kind::Light {
                method,
                has_modes: method == "RGBCCT.Set",
            };
            let wish = Wish::On(Glow {
                brightness: Some(128),
                color: Some(color),
                effect: None,
                transition: Some(0.1),
            });
            let asks = params.map(|mut params| {
                for (name, value) in [
                    ("id", json!(3)),
                    ("on", json!(true)),
                    ("brightness", json!(50)),
                    // The shortest it knows.
                    ("transition_duration", json!(0.5)),
                ] {
                    params[name] = value;
                }
                vec![(method.to_owned(), params)]
            });
            assert_eq!(asked(&kind, &wish), asks, "{method} {color:?}");
            let effect = Wish::On(Glow {
                effect: Some("Flash".to_owned()),
                ..Glow::default()
            });
            assert_eq!(asked(&kind, &effect), None);
        }
    }

    #[test]
    fn an_order_says_what_it_sets() -> Result<(), NotDone> {
        let sets = |kind: Kind, wish: &Wish| -> Result<Vec<&'static str>, NotDone> {
            let key = "one:3".to_owned();
            let orders = Target { key, id: 3, kind }.orders(wish)?;
            Ok(orders.into_iter().flat_map(|order| order.sets).collect())
        };
        let cover = || Kind::Cover {
            has_position: true,
            has_slats: true,
        };
        // Slats that wait are not to be seen any more once it opens, and the
        // other way round they are.
        assert_eq!(sets(cover(), &Wish::Open)?, ["position", "tilt"]);
        assert_eq!(sets(cover(), &Wish::Stop)?, ["position", "tilt"]);
        assert_eq!(sets(cover(), &Wish::Position(3))?, ["position"]);
        assert_eq!(sets(cover(), &Wish::Tilt(3))?, ["tilt"]);
        let light = Kind::Light {
            method: "RGB.Set",
            has_modes: false,
        };
        let wish = Wish::On(Glow {
            brightness: Some(1),
            color: Some(Color::Rgb([1, 2, 3])),
            ..Glow::default()
        });
        assert_eq!(sets(light, &wish)?, ["on", "brightness", "color"]);
        Ok(())
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device of the first generation, as paths with
//! parameters (`components/shelly/{light,switch,cover,climate}.py`, release
//! 2026.12.3).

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
    /// What says how bright it is: `gain` for colours, `brightness` for white.
    pub levels: Vec<&'static str>,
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
            for name in &self.levels {
                params[*name] = json!(percent(brightness));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What `kind` is asked for `wish`: the parameters and what they set.
    fn asked(kind: &Kind, wish: &Wish) -> Option<(Value, Vec<&'static str>)> {
        let target = Target {
            block: "one_0".to_owned(),
            path: "one/0".to_owned(),
            kind: kind.clone(),
        };
        let mut orders = target.orders(wish).ok()?;
        let order = orders.pop().filter(|_| orders.is_empty())?;
        assert_eq!((order.to.as_str(), order.part.as_str()), ("one/0", "one_0"));
        Some((Value::Object(order.params), order.sets))
    }

    fn every_wish() -> Vec<Wish> {
        vec![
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
            Wish::Set(Setting::HvacMode("heat".to_owned())),
            Wish::Set(Setting::HvacMode("off".to_owned())),
            Wish::Set(Setting::HvacMode("cool".to_owned())),
            Wish::Set(Setting::PresetMode("none".to_owned())),
            Wish::Set(Setting::PresetMode("Weekday".to_owned())),
            Wish::Set(Setting::PresetMode("Never".to_owned())),
            Wish::Set(Setting::Number(12.0)),
            Wish::Set(Setting::Option("One".to_owned())),
            Wish::Set(Setting::Text("a".to_owned())),
        ]
    }

    /// The numbers of the wishes `kind` can do, and what it is asked for.
    fn can(kind: &Kind) -> Vec<(usize, Value)> {
        let wishes = every_wish().into_iter().enumerate();
        wishes
            .filter_map(|(place, wish)| Some((place, asked(kind, &wish)?.0)))
            .collect()
    }

    #[test]
    fn each_kind_does_what_it_can_and_nothing_else() {
        let (on, off) = (json!({"turn": "on"}), json!({"turn": "off"}));
        let switches = vec![(0, on), (1, off)];
        assert_eq!(can(&Kind::Relay), switches);
        assert_eq!(can(&Kind::Light(Lamp::default())), switches);
        let mut moves = vec![
            (2, json!({"go": "open"})),
            (3, json!({"go": "close"})),
            (4, json!({"go": "stop"})),
        ];
        let has_position = false;
        assert_eq!(can(&Kind::Blind { has_position }), moves);
        moves.push((5, json!({"go": "to_pos", "roller_pos": 30})));
        let has_position = true;
        assert_eq!(can(&Kind::Blind { has_position }), moves);
        assert_eq!(can(&Kind::Valve), [(17, json!({"pos": 12}))]);
        for position in [-1.0, 101.0] {
            let wish = Wish::Set(Setting::Number(position));
            assert_eq!(asked(&Kind::Valve, &wish), None);
        }
        for (is_fahrenheit, warm, last, cold) in
            [(false, 20.5, 22.0, 4.0), (true, 68.9, 71.6, 39.2)]
        {
            let kind = Kind::Thermostat {
                last: 22.0,
                presets: vec!["none".to_owned(), "Weekday".to_owned()],
                is_fahrenheit,
            };
            let degrees = |degrees: f64| json!({"target_t": degrees, "target_t_enabled": 1});
            assert_eq!(
                can(&kind),
                [
                    (10, degrees(warm)),
                    (11, degrees(last)),
                    (12, degrees(cold)),
                    (14, json!({"schedule": 0})),
                    (15, json!({"schedule": 1, "schedule_profile": 1})),
                ]
            );
            for degrees in [3.9, 31.1] {
                let wish = Wish::Set(Setting::Temperature(degrees));
                assert_eq!(asked(&kind, &wish), None);
            }
        }
    }

    #[test]
    fn a_lamp_is_told_only_what_it_knows() {
        const EFFECTS: &[&str] = &["Off", "Flash"];
        let glow = |color, effect: Option<&str>| {
            Wish::On(Glow {
                brightness: Some(128),
                color,
                effect: effect.map(str::to_owned),
                transition: Some(9.0),
            })
        };
        let colors = Lamp {
            levels: vec!["gain"],
            has_transition: true,
            has_colors: true,
            whites: Some((3000, 6500)),
            effects: Some(EFFECTS),
            mode: Some("white"),
            ..Lamp::default()
        };
        let four = Lamp {
            has_colors: true,
            has_white: true,
            ..Lamp::default()
        };
        let (kelvin, rgb) = (Color::Kelvin(9000), Color::Rgb([1, 2, 3]));
        let rgbw = Color::Rgbw([1, 2, 3, 4]);
        let all = vec!["on", "brightness", "color"];
        for (lamp, wish, asks) in [
            (
                &colors,
                glow(Some(kelvin), None),
                Some((
                    json!({"turn": "on", "gain": 50, "temp": 6500, "transition": 5000}),
                    all.clone(),
                )),
            ),
            (
                &colors,
                glow(Some(rgb), None),
                Some((
                    json!({
                        "turn": "on", "gain": 50, "red": 1, "green": 2, "blue": 3,
                        "mode": "color", "transition": 5000,
                    }),
                    all.clone(),
                )),
            ),
            (&colors, glow(Some(rgbw), None), None),
            (
                &colors,
                glow(None, Some("Flash")),
                Some((
                    json!({
                        "turn": "on", "gain": 50, "effect": 1, "mode": "color",
                        "transition": 5000,
                    }),
                    vec!["on", "brightness", "effect"],
                )),
            ),
            (&colors, glow(None, Some("Candle")), None),
            (
                &four,
                glow(Some(rgbw), None),
                Some((
                    json!({"turn": "on", "red": 1, "green": 2, "blue": 3, "white": 4}),
                    all,
                )),
            ),
            (&four, glow(Some(rgb), None), None),
            (&four, glow(Some(kelvin), None), None),
            (&four, glow(None, Some("Flash")), None),
            (&Lamp::default(), glow(Some(rgb), None), None),
            (
                &colors,
                Wish::Off {
                    transition: Some(1.5),
                },
                Some((json!({"turn": "off", "transition": 1500}), vec!["on"])),
            ),
        ] {
            assert_eq!(asked(&Kind::Light(lamp.clone()), &wish), asks, "{wish:?}");
        }
    }
}

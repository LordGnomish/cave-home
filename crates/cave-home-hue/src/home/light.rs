// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/light.py
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/group.py (_update_values)
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/helpers.py
// Source: home-assistant/core@2026.5.2 homeassistant/components/light/__init__.py (attributes)
//! What a lamp shows and what it can be asked for: brightness from 1 to 255
//! and white in Kelvin in the home, percent and mirek at the bridge.

use super::scenes::Choice;
use crate::v2::color::{
    hs_to_xy, hsv_to_rgb, kelvin_to_hs, kelvin_to_mired, mirek_to_kelvin, rgb_to_hs, xy_to_full_rgb,
};
use cave_home_hub::command::{Color, TurnOn};
use cave_home_hub::feature::light::{EFFECT, FLASH, TRANSITION};
use cave_home_hub::{Attributes, ControlError};
use serde_json::{Value, json};
use std::time::Duration;

/// The mirek of most lamps, for one that does not say what it can.
const COLDEST: u16 = 153;
const WARMEST: u16 = 500;

/// What the bridge calls no effect, and what the home calls it
/// (`EFFECT_OFF`). Rules from before Home Assistant 2025.4 have the other word
/// for it, which it still understands (`DEPRECATED_EFFECT_NONE`).
const NO_EFFECT: &str = "no_effect";
const OFF: &str = "off";
const OFF_BEFORE: &str = "None";

/// How long an effect with an end takes if nobody says, a sunrise for example,
/// and the longest the bridge takes for one and for a transition.
const TIMED: u64 = 600_000;
const LONGEST_TIMED: u64 = 21_600_000;
pub const LONGEST_TRANSITION: u64 = 6_000_000;

/// What a lamp, or several together, can do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Abilities {
    pub is_dimmable: bool,
    /// The coldest and the warmest white, in mirek.
    pub whites: Option<(u16, u16)>,
    pub has_colors: bool,
    /// `supported_features`: whether it can take its time, whether it can
    /// flash and whether it has effects ([`cave_home_hub::feature::light`]).
    pub features: u32,
    /// The names of its effects: those that go on until somebody ends them,
    /// and those that end by themselves, a sunrise for example.
    pub effects: Vec<String>,
    pub timed_effects: Vec<String>,
}

/// How a lamp or a scene was last, as far as a command goes by it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Now {
    is_on: bool,
    brightness: Option<f64>,
    effect: Option<String>,
    /// How bright it was before it went off slowly.
    before: Option<f64>,
    /// When it was chosen last, for a scene.
    pub choice: Choice,
}

impl Now {
    /// The bridge has said how the lamp is.
    pub fn see(&mut self, look: &Look) {
        if look.is_on && !self.is_on {
            self.before = None;
        }
        self.is_on = look.is_on;
        self.brightness = look.brightness;
        self.effect.clone_from(&look.effect);
    }

    /// The brightness to come back to after it has gone off slowly. The bridge
    /// only knows how bright it was at the last moment, which is hardly at all.
    pub fn to_come_back_to(&self) -> Option<f64> {
        self.brightness.filter(|_| self.is_on)
    }

    /// It is going off slowly, and was as bright as `before`.
    pub fn goes_off_slowly(&mut self, before: Option<f64>) {
        self.before = before.or(self.before);
    }
}

/// What a lamp is asked to do with its effects.
enum Effect<'a> {
    Leave,
    End { is_timed: bool },
    Begin(&'a str),
    BeginTimed(&'a str),
}

impl Abilities {
    /// What the bridge is asked for so that a lamp is as `wanted` says.
    ///
    /// The home asks a lamp for what its attributes say it has: a white in
    /// Kelvin, or a colour as a point of the colour space. What is warmer or
    /// colder than the lamp can is as warm or as cold as it gets.
    ///
    /// # Errors
    /// The lamp has nothing of the kind.
    pub fn turn_on(&self, wanted: &TurnOn, now: &Now) -> Result<Value, ControlError> {
        let mut body = json!({"on": {"on": true}});
        let percent = wanted
            .brightness
            .map(|brightness| f64::from(brightness.get()) / 255.0 * 100.0)
            .or(now.before);
        if let Some(percent) = percent.filter(|_| self.is_dimmable) {
            body["dimming"] = json!({ "brightness": percent });
        }
        let transition = wanted.transition.map(milliseconds);
        let is_timed = match self.effect(wanted, now)? {
            Effect::Begin(effect) => {
                // It has its own colours, and begins at once.
                body["effects"] = json!({ "effect": effect });
                return Ok(body);
            }
            Effect::BeginTimed(effect) => {
                let duration = transition.unwrap_or(TIMED).min(LONGEST_TIMED);
                body["timed_effects"] = json!({"effect": effect, "duration": duration});
                return Ok(body);
            }
            Effect::End { is_timed } => Some(is_timed),
            Effect::Leave => None,
        };
        self.put_color(&mut body, wanted.color)?;
        if let Some(transition) = transition {
            body["dynamics"] = json!({"duration": transition.min(LONGEST_TRANSITION)});
        }
        match is_timed {
            None => {}
            Some(true) => body["timed_effects"] = json!({ "effect": NO_EFFECT }),
            Some(false) => {
                let color = ["color", "color_temperature"]
                    .into_iter()
                    .find_map(|name| Some((name, body.get(name)?.clone())));
                if let Some((name, color)) = color {
                    // It would not count besides the effect, if the end of the
                    // effect does not say it as well.
                    let mut end = json!({"effect": NO_EFFECT, "parameters": {}});
                    end["parameters"][name] = color;
                    body["effects_v2"] = json!({ "action": end });
                } else {
                    body["effects"] = json!({ "effect": NO_EFFECT });
                }
            }
        }
        Ok(body)
    }

    /// What `wanted` means for the effects of the lamp.
    fn effect<'a>(&self, wanted: &'a TurnOn, now: &Now) -> Result<Effect<'a>, ControlError> {
        let has = |effects: &[String], name: &str| effects.iter().any(|effect| effect == name);
        Ok(match wanted.effect.as_deref() {
            None => Effect::Leave,
            // To end what is not there can do harm
            // (https://github.com/home-assistant/core/issues/122165).
            Some(OFF | OFF_BEFORE) => now.effect.as_ref().map_or(Effect::Leave, |effect| {
                let is_timed = has(&self.timed_effects, effect);
                Effect::End { is_timed }
            }),
            Some(name) if has(&self.effects, name) => Effect::Begin(name),
            Some(name) if has(&self.timed_effects, name) => Effect::BeginTimed(name),
            Some(_) => return Err(ControlError::NotSupported),
        })
    }

    fn put_color(&self, body: &mut Value, color: Option<Color>) -> Result<(), ControlError> {
        match (color, self.whites) {
            (None, _) => {}
            (Some(Color::Kelvin(kelvin)), Some((coldest, warmest))) => {
                // Below that there is no mirek that fits.
                let mirek = kelvin_to_mired(kelvin.max(100)).max(coldest).min(warmest);
                body["color_temperature"] = json!({ "mirek": mirek });
            }
            (Some(Color::Xy(x, y)), _) if self.has_colors => {
                body["color"] = json!({"xy": {"x": x, "y": y}});
            }
            _ => return Err(ControlError::NotSupported),
        }
        Ok(())
    }
}

/// What the bridge is asked for so that a lamp goes off.
pub fn turn_off(transition: Option<Duration>) -> Value {
    let mut body = json!({"on": {"on": false}});
    if let Some(transition) = transition {
        let duration = milliseconds(transition).min(LONGEST_TRANSITION);
        body["dynamics"] = json!({ "duration": duration });
    }
    body
}

/// `time` in milliseconds, in the steps of 100 that the bridge knows.
pub fn milliseconds(time: Duration) -> u64 {
    let steps = whole(time.as_secs_f64() * 10.0);
    u64::try_from(steps).unwrap_or_default().saturating_mul(100)
}

/// How a lamp is, or several together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    pub is_on: bool,
    pub can: Abilities,
    /// In percent.
    pub brightness: Option<f64>,
    pub kelvin: Option<u32>,
    pub xy: Option<(f64, f64)>,
    /// Whether it is white by its Kelvin at the moment, and not by a colour.
    pub is_white: bool,
    pub is_dynamic: bool,
    /// The effect that goes on at the moment.
    pub effect: Option<String>,
}

impl Look {
    /// The lamp `light`, `None` if it does not even say whether it is on.
    pub fn of(light: &Value) -> Option<Self> {
        let white = &light["color_temperature"];
        let schema = &white["mirek_schema"];
        let mirek = |value: &Value| u16::try_from(value.as_u64()?).ok().filter(|m| *m > 0);
        let whites = white.is_object().then(|| {
            let coldest = mirek(&schema["mirek_minimum"]).unwrap_or(COLDEST);
            let warmest = mirek(&schema["mirek_maximum"]).unwrap_or(WARMEST);
            (coldest, warmest)
        });
        let xy = &light["color"]["xy"];
        let is_dimmable = light["dimming"].is_object();
        let alerts = light["alert"]["action_values"].as_array();
        let (effects, timed_effects) =
            (effects(&light["effects"]), effects(&light["timed_effects"]));
        let features = [
            (is_dimmable, TRANSITION),
            (alerts.is_some_and(|ways| !ways.is_empty()), FLASH),
            (!(effects.is_empty() && timed_effects.is_empty()), EFFECT),
        ];
        let features = features.into_iter().filter(|(can, _)| *can);
        Some(Self {
            is_on: light["on"]["on"].as_bool()?,
            can: Abilities {
                is_dimmable,
                whites,
                has_colors: light["color"].is_object(),
                features: features.map(|(_, feature)| feature).sum(),
                effects,
                timed_effects,
            },
            brightness: light["dimming"]["brightness"].as_f64(),
            kelvin: mirek(&white["mirek"]).map(mirek_to_kelvin),
            xy: xy["x"].as_f64().zip(xy["y"].as_f64()),
            is_white: white["mirek_valid"] == json!(true),
            is_dynamic: light["dynamics"]["status"] == json!("dynamic_palette"),
            effect: ["effects", "timed_effects"]
                .into_iter()
                .filter_map(|kind| light[kind]["status"].as_str())
                .find(|status| *status != NO_EFFECT)
                .map(str::to_owned),
        })
    }

    /// `lamps` as one: what one of them can do, all of them can, and the rest
    /// is the average of those that are on. What Home Assistant shows of a
    /// group is made of its lamps as well, but for whether it is on. A group
    /// has no effects of its own; it can always take its time and flash.
    pub fn together(is_on: bool, lamps: &[Self]) -> Self {
        let mut all = Self {
            is_on,
            is_dynamic: lamps.iter().any(|lamp| lamp.is_dynamic),
            can: Abilities {
                features: TRANSITION | FLASH,
                ..Abilities::default()
            },
            ..Self::default()
        };
        let (mut brightness, mut kelvin) = (Vec::new(), Vec::new());
        let (mut x, mut y) = (Vec::new(), Vec::new());
        let mut in_color = 0;
        for lamp in lamps {
            all.can.is_dimmable |= lamp.can.is_dimmable;
            all.can.has_colors |= lamp.can.has_colors;
            all.can.whites = lamp.can.whites.or(all.can.whites);
            // Those of the last one, as long as none is on.
            all.kelvin = lamp.kelvin.or(all.kelvin);
            all.xy = lamp.xy.or(all.xy);
            if !lamp.is_on {
                continue;
            }
            brightness.extend(lamp.brightness);
            let white = lamp.kelvin.filter(|_| lamp.is_white);
            kelvin.extend(white.map(f64::from));
            if let Some(xy) = lamp.xy {
                x.push(xy.0);
                y.push(xy.1);
                in_color += usize::from(white.is_none());
            }
        }
        all.brightness = average(&brightness);
        if let Some(xy) = average(&x).zip(average(&y)) {
            all.xy = Some((rounded(xy.0, 5), rounded(xy.1, 5)));
        }
        if let Some(kelvin) = average(&kelvin) {
            all.kelvin = u32::try_from(whole(kelvin)).ok();
        }
        all.is_white = kelvin.len() > in_color;
        all
    }

    /// The colour mode it is in, in the words of Home Assistant.
    const fn mode(&self) -> &'static str {
        match self.can {
            Abilities {
                whites: Some(_),
                has_colors,
                ..
            } if self.is_white || !has_colors => "color_temp",
            Abilities {
                has_colors: true, ..
            } => "xy",
            Abilities {
                is_dimmable: true, ..
            } => "brightness",
            _ => "onoff",
        }
    }

    /// The attributes Home Assistant has for a light. Those that are about
    /// how it shines are empty while it is off.
    pub fn attributes(&self) -> Attributes {
        let mut shown = Attributes::new();
        let mut has = |name: &str, value: Value| shown.insert(name.to_owned(), value);
        let mode = self.mode();
        let mut modes = Vec::new();
        if let Some((coldest, warmest)) = self.can.whites {
            modes.push("color_temp");
            has("min_color_temp_kelvin", json!(mirek_to_kelvin(warmest)));
            has("max_color_temp_kelvin", json!(mirek_to_kelvin(coldest)));
        }
        if self.can.has_colors {
            modes.push("xy");
        }
        if modes.is_empty() {
            modes.push(mode);
        }
        has("supported_color_modes", json!(modes));
        has("supported_features", json!(self.can.features));
        if self.can.features & EFFECT != 0 {
            let names = std::iter::once(OFF);
            let names = names.chain(self.can.effects.iter().map(String::as_str));
            let names = names.chain(self.can.timed_effects.iter().map(String::as_str));
            has("effect_list", json!(names.collect::<Vec<_>>()));
            let effect = self.effect.as_deref().unwrap_or(OFF);
            has("effect", json!(self.is_on.then_some(effect)));
        }
        has("color_mode", json!(self.is_on.then_some(mode)));
        if mode != "onoff" {
            let brightness = self.brightness.filter(|_| self.is_on);
            let brightness = brightness.map(|percent| whole(percent / 100.0 * 255.0));
            has("brightness", json!(brightness));
        }
        let kelvin = self.kelvin.filter(|_| self.is_on && mode == "color_temp");
        if self.can.whites.is_some() {
            has("color_temp_kelvin", json!(kelvin));
        }
        if self.can.whites.is_some() || self.can.has_colors {
            let color = match self.xy.filter(|_| self.is_on && mode == "xy") {
                Some((x, y)) => {
                    let rgb = xy_to_full_rgb(x, y);
                    let hs = rgb_to_hs(rgb.0.into(), rgb.1.into(), rgb.2.into());
                    Some((hs, rgb, (rounded(x, 6), rounded(y, 6))))
                }
                None => kelvin.map(|kelvin| {
                    let (h, s) = kelvin_to_hs(kelvin);
                    ((h, s), hsv_to_rgb(h, s, 100.0), hs_to_xy(h, s))
                }),
            };
            has("hs_color", json!(color.map(|(hs, _, _)| hs)));
            has("rgb_color", json!(color.map(|(_, rgb, _)| rgb)));
            has("xy_color", json!(color.map(|(_, _, xy)| xy)));
        }
        shown
    }
}

/// The names of the effects in `feature` of a lamp.
fn effects(feature: &Value) -> Vec<String> {
    let names = feature["status_values"].as_array().into_iter().flatten();
    names
        .filter_map(Value::as_str)
        .filter(|name| *name != NO_EFFECT)
        .map(str::to_owned)
        .collect()
}

fn average(values: &[f64]) -> Option<f64> {
    let count = u32::try_from(values.len())
        .ok()
        .filter(|count| *count > 0)?;
    Some(values.iter().sum::<f64>() / f64::from(count))
}

/// The whole number next to `value`, from the middle to the even one, as
/// Python rounds. 0 for what is none.
pub fn whole(value: f64) -> i64 {
    // Written and read, because a cast would say nothing about what is beyond.
    format!("{:.0}", value.round_ties_even())
        .parse()
        .unwrap_or(0)
}

/// `value` with so many `places` behind the point.
fn rounded(value: f64, places: usize) -> f64 {
    format!("{value:.places$}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU8;

    fn lamp(on: bool, brightness: f64, mirek: Option<u16>) -> Value {
        json!({
            "on": {"on": on}, "dimming": {"brightness": brightness},
            "color_temperature": {
                "mirek": mirek, "mirek_valid": mirek.is_some(),
                "mirek_schema": {"mirek_minimum": 153, "mirek_maximum": 454},
            },
            "color": {"xy": {"x": 0.4573, "y": 0.41}},
        })
    }

    fn shown(light: &Value) -> Value {
        json!(Look::of(light).map(|look| look.attributes()))
    }

    // The colours below are what `homeassistant/util/color.py`, release
    // 2026.5.2, gives for the same lamps.

    #[test]
    fn a_lamp_shows_its_colour_or_its_white() {
        let common = json!({
            "min_color_temp_kelvin": 2202, "max_color_temp_kelvin": 6535,
            "supported_color_modes": ["color_temp", "xy"], "supported_features": 32,
        });
        let with = |more: Value| {
            let mut all = common.clone();
            for (name, value) in more.as_object().into_iter().flatten() {
                all[name] = value.clone();
            }
            all
        };
        assert_eq!(
            shown(&lamp(true, 50.2, None)),
            with(json!({
                "color_mode": "xy", "brightness": 128, "color_temp_kelvin": null,
                "xy_color": [0.4573, 0.41], "rgb_color": [255, 207, 120],
                "hs_color": [38.667, 52.941],
            }))
        );
        assert_eq!(
            shown(&lamp(true, 100.0, Some(366))),
            with(json!({
                "color_mode": "color_temp", "brightness": 255, "color_temp_kelvin": 2732,
                "xy_color": [0.522, 0.387], "rgb_color": [255, 168, 90],
                "hs_color": [28.327, 64.71],
            }))
        );
        assert_eq!(
            shown(&lamp(false, 100.0, Some(366))),
            with(json!({
                "color_mode": null, "brightness": null, "color_temp_kelvin": null,
                "xy_color": null, "rgb_color": null, "hs_color": null,
            }))
        );
    }

    #[test]
    fn a_lamp_shows_nothing_it_cannot_do() {
        assert_eq!(
            shown(&json!({"on": {"on": true}, "dimming": {"brightness": 20.0}})),
            json!({
                "supported_color_modes": ["brightness"], "supported_features": 32,
                "color_mode": "brightness", "brightness": 51,
            })
        );
        assert_eq!(
            shown(&json!({"on": {"on": true}})),
            json!({
                "supported_color_modes": ["onoff"], "supported_features": 0,
                "color_mode": "onoff",
            })
        );
        assert_eq!(Look::of(&json!({"dimming": {"brightness": 20.0}})), None);
    }

    #[test]
    fn lamps_together_are_the_average_of_those_that_are_on() {
        let lamps: Vec<Look> = [
            lamp(true, 40.0, Some(250)),
            lamp(true, 80.0, Some(500)),
            lamp(false, 100.0, None),
            json!({"on": {"on": true}}),
        ]
        .iter()
        .filter_map(Look::of)
        .collect();
        let all = Look::together(true, &lamps);
        assert_eq!(all.brightness, Some(60.0));
        assert_eq!(all.kelvin, Some(3000));
        assert_eq!(all.mode(), "color_temp");
        // As many in a colour as in a white: the colour is shown.
        let lamps: Vec<Look> = [lamp(true, 40.0, Some(250)), lamp(true, 80.0, None)]
            .iter()
            .filter_map(Look::of)
            .collect();
        assert_eq!(Look::together(true, &lamps).mode(), "xy");
        assert_eq!(Look::together(false, &[]).mode(), "onoff");
    }

    #[test]
    fn a_lamp_is_not_asked_for_what_it_cannot_do() {
        let wanted = |color| TurnOn {
            brightness: NonZeroU8::new(255),
            color,
            ..TurnOn::default()
        };
        let (white, colored) = (Color::Kelvin(4000), Color::Xy(0.522, 0.387));
        let now = Now::default();
        let plain = Abilities::default();
        let whites = Abilities {
            whites: Some((153, 454)),
            ..plain.clone()
        };
        let colors = Abilities {
            has_colors: true,
            ..plain.clone()
        };
        assert_eq!(
            plain.turn_on(&wanted(None), &now),
            Ok(json!({"on": {"on": true}}))
        );
        for (lamp, color) in [
            (&plain, white),
            (&plain, colored),
            (&colors, white),
            (&whites, colored),
            // The home asks for a colour in no other way.
            (&colors, Color::Rgb(1, 2, 3)),
        ] {
            let refused = lamp.turn_on(&wanted(Some(color)), &now);
            assert_eq!(refused, Err(ControlError::NotSupported), "{color:?}");
        }
        assert_eq!(
            colors.turn_on(&wanted(Some(colored)), &now),
            Ok(json!({"on": {"on": true}, "color": {"xy": {"x": 0.522, "y": 0.387}}}))
        );
        for (kelvin, mirek) in [(0, 454), (2000, 454), (4000, 250), (u32::MAX, 153)] {
            assert_eq!(
                whites.turn_on(&wanted(Some(Color::Kelvin(kelvin))), &now),
                Ok(json!({"on": {"on": true}, "color_temperature": {"mirek": mirek}}))
            );
        }
    }
}

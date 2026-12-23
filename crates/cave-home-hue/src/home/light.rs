// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/light.py
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/group.py (_update_values)
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/helpers.py
// Source: home-assistant/core@2026.5.2 homeassistant/components/light/__init__.py (attributes)
//! What a lamp shows and what it can be asked for: brightness from 1 to 255
//! and white in Kelvin in the home, percent and mirek at the bridge.

use crate::v2::color::{
    hs_to_xy, hsv_to_rgb, kelvin_to_hs, kelvin_to_mired, mirek_to_kelvin, rgb_to_hs, rgb_to_xy,
    xy_to_full_rgb,
};
use cave_home_hub::{Attributes, ControlError};
use serde_json::{Value, json};
use std::num::NonZeroU8;

/// The mirek of most lamps, for one that does not say what it can.
const COLDEST: u16 = 153;
const WARMEST: u16 = 500;

/// How a lamp shall be when it is switched on. What is `None` stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LightChange {
    /// From 1 to 255. A lamp that cannot be dimmed takes no notice of it.
    pub brightness: Option<NonZeroU8>,
    pub color: Option<LightColor>,
}

/// A colour, in one of the ways Home Assistant knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LightColor {
    /// A white. What is warmer or colder than the lamp can is as warm or as
    /// cold as it gets.
    Kelvin(u32),
    /// A point of the CIE 1931 colour space, both from 0 to 1.
    Xy(f64, f64),
    /// Red, green and blue. How bright it is, is for the brightness to say.
    Rgb(u8, u8, u8),
    /// The hue from 0 to 360 and the saturation from 0 to 100.
    Hs(f64, f64),
}

/// What a lamp, or several together, can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Abilities {
    pub is_dimmable: bool,
    /// The coldest and the warmest white, in mirek.
    pub whites: Option<(u16, u16)>,
    pub has_colors: bool,
}

impl Abilities {
    /// What the bridge is asked for so that a lamp is as `change` says.
    ///
    /// # Errors
    /// The lamp has no colours, or not even whites.
    pub fn turn_on(self, change: LightChange) -> Result<Value, ControlError> {
        let mut body = json!({"on": {"on": true}});
        if let Some(brightness) = change.brightness.filter(|_| self.is_dimmable) {
            let percent = f64::from(brightness.get()) / 255.0 * 100.0;
            body["dimming"] = json!({ "brightness": percent });
        }
        let xy = match change.color {
            None => return Ok(body),
            Some(LightColor::Kelvin(kelvin)) => {
                if let Some((coldest, warmest)) = self.whites {
                    // Below that there is no mirek that fits.
                    let mirek = kelvin_to_mired(kelvin.max(100)).max(coldest).min(warmest);
                    body["color_temperature"] = json!({ "mirek": mirek });
                    return Ok(body);
                }
                let (h, s) = kelvin_to_hs(kelvin);
                hs_to_xy(h, s)
            }
            Some(LightColor::Xy(x, y)) => (x, y),
            Some(LightColor::Rgb(red, green, blue)) => {
                let (x, y, _) = rgb_to_xy(red, green, blue);
                (x, y)
            }
            Some(LightColor::Hs(h, s)) => hs_to_xy(h, s),
        };
        let is_part = |part: &f64| (0.0..=1.0).contains(part);
        let is_color = is_part(&xy.0) && is_part(&xy.1);
        if !self.has_colors || !is_color {
            return Err(ControlError::NotSupported);
        }
        body["color"] = json!({"xy": {"x": xy.0, "y": xy.1}});
        Ok(body)
    }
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
        Some(Self {
            is_on: light["on"]["on"].as_bool()?,
            can: Abilities {
                is_dimmable: light["dimming"].is_object(),
                whites,
                has_colors: light["color"].is_object(),
            },
            brightness: light["dimming"]["brightness"].as_f64(),
            kelvin: mirek(&white["mirek"]).map(mirek_to_kelvin),
            xy: xy["x"].as_f64().zip(xy["y"].as_f64()),
            is_white: white["mirek_valid"] == json!(true),
            is_dynamic: light["dynamics"]["status"] == json!("dynamic_palette"),
        })
    }

    /// `lamps` as one: what one of them can do, all of them can, and the rest
    /// is the average of those that are on. What Home Assistant shows of a
    /// group is made of its lamps as well, but for whether it is on.
    pub fn together(is_on: bool, lamps: &[Self]) -> Self {
        let mut all = Self {
            is_on,
            is_dynamic: lamps.iter().any(|lamp| lamp.is_dynamic),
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
        // It takes neither an effect nor a transition nor a flash.
        has("supported_features", json!(0));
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
            "supported_color_modes": ["color_temp", "xy"], "supported_features": 0,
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
                "supported_color_modes": ["brightness"], "supported_features": 0,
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
        let change = |color| LightChange {
            brightness: NonZeroU8::new(255),
            color: Some(color),
        };
        let plain = Abilities::default();
        let bright = LightChange {
            brightness: NonZeroU8::new(255),
            color: None,
        };
        assert_eq!(plain.turn_on(bright), Ok(json!({"on": {"on": true}})));
        for color in [LightColor::Kelvin(3000), LightColor::Rgb(1, 2, 3)] {
            assert_eq!(
                plain.turn_on(change(color)),
                Err(ControlError::NotSupported)
            );
        }
        let colors = Abilities {
            has_colors: true,
            ..plain
        };
        // The nearest colour, for a lamp without whites.
        assert_eq!(
            colors.turn_on(change(LightColor::Kelvin(2732))),
            Ok(json!({"on": {"on": true}, "color": {"xy": {"x": 0.522, "y": 0.387}}}))
        );
        for (x, y) in [(1.5, 0.3), (f64::NAN, 0.3), (0.3, -0.1)] {
            let refused = colors.turn_on(change(LightColor::Xy(x, y)));
            assert_eq!(refused, Err(ControlError::NotSupported));
        }
        let whites = Abilities {
            whites: Some((153, 454)),
            ..plain
        };
        for (kelvin, mirek) in [(0, 454), (2000, 454), (4000, 250), (u32::MAX, 153)] {
            assert_eq!(
                whites.turn_on(change(LightColor::Kelvin(kelvin))),
                Ok(json!({"on": {"on": true}, "color_temperature": {"mirek": mirek}}))
            );
        }
    }
}

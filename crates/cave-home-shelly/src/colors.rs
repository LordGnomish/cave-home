// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.5.2 homeassistant/util/color.py
//! One colour in the forms in which a home shows it.

use serde_json::{Value, json};

/// The hue from 0 to 360 and the saturation from 0 to 100
/// (`color_RGB_to_hs`).
fn hs([red, green, blue]: [f64; 3]) -> (f64, f64) {
    let most = red.max(green).max(blue);
    let least = red.min(green).min(blue);
    let range = most - least;
    if range <= 0.0 {
        return (0.0, 0.0);
    }
    let [r, g, b] = [red, green, blue].map(|part| (most - part) / range);
    let hue = if red >= most {
        b - g
    } else if green >= most {
        2.0 + r - b
    } else {
        4.0 + g - r
    };
    let hue = (hue / 6.0).rem_euclid(1.0) * 360.0;
    (places(hue, 3), places(range / most * 100.0, 3))
}

/// The point in the CIE 1931 colour space (`color_RGB_to_xy`).
fn xy(rgb: [f64; 3]) -> (f64, f64) {
    let [r, g, b] = rgb.map(|part| {
        let part = part / 255.0;
        if part > 0.040_45 {
            ((part + 0.055) / 1.055).powf(2.4)
        } else {
            part / 12.92
        }
    });
    let x = b.mul_add(0.162_028, r.mul_add(0.664_511, g * 0.154_324));
    let y = b.mul_add(0.047_685, r.mul_add(0.283_881, g * 0.668_433));
    let z = b.mul_add(0.986_039, r.mul_add(0.000_088, g * 0.072_310));
    let all = x + y + z;
    if all <= 0.0 {
        return (0.0, 0.0);
    }
    (places(x / all, 3), places(y / all, 3))
}

/// The full colour of this hue and saturation (`color_hs_to_RGB`).
fn from_hs((hue, saturation): (f64, f64)) -> [f64; 3] {
    let sector = hue / 60.0;
    let within = sector.rem_euclid(1.0);
    let saturation = saturation / 100.0;
    let low = 1.0 - saturation;
    let falling = saturation.mul_add(-within, 1.0);
    let rising = saturation.mul_add(-(1.0 - within), 1.0);
    let rgb = match whole(sector.floor()).rem_euclid(6) {
        0 => [1.0, rising, low],
        1 => [falling, 1.0, low],
        2 => [low, 1.0, rising],
        3 => [low, falling, 1.0],
        4 => [rising, low, 1.0],
        _ => [1.0, low, falling],
    };
    rgb.map(|part| (part * 255.0).round_ties_even())
}

/// A white of so many Kelvin as a hue and a saturation
/// (`color_temperature_to_hs`, from the approximation of Tanner Helland).
fn white(kelvin: f64) -> (f64, f64) {
    let warmth = kelvin.clamp(1000.0, 40_000.0) / 100.0;
    let part = |value: f64| value.clamp(0.0, 255.0);
    let is_warm = warmth <= 66.0;
    let red = if is_warm {
        255.0
    } else {
        part(329.698_727_446 * (warmth - 60.0).powf(-0.133_204_759_2))
    };
    let green = if is_warm {
        part(99.470_802_586_1f64.mul_add(warmth.ln(), -161.119_568_166_1))
    } else {
        part(288.122_169_528_3 * (warmth - 60.0).powf(-0.075_514_849_2))
    };
    let blue = if warmth >= 66.0 {
        255.0
    } else if warmth <= 19.0 {
        0.0
    } else {
        part(138.517_731_223_1f64.mul_add((warmth - 10.0).ln(), -305.044_792_730_7))
    };
    hs([red, green, blue])
}

/// `hs_color`, `rgb_color` and `xy_color` of a colour.
pub fn of_rgb(rgb: [f64; 3]) -> [Value; 3] {
    [json!(hs(rgb)), json!(rgb.map(whole)), json!(xy(rgb))]
}

/// The same for a colour with a white next to it (`color_rgbw_to_rgb`).
pub fn of_rgbw([red, green, blue, white]: [f64; 4]) -> [Value; 3] {
    let most = red.max(green).max(blue).max(white);
    let sum = [red, green, blue].map(|part| part + white);
    let most_of_sum = sum[0].max(sum[1]).max(sum[2]);
    let factor = if most_of_sum > 0.0 {
        most / most_of_sum
    } else {
        0.0
    };
    of_rgb(sum.map(|part| (part * factor).round_ties_even()))
}

/// The same for a white of so many Kelvin.
pub fn of_kelvin(kelvin: f64) -> [Value; 3] {
    let color = white(kelvin);
    let rgb = from_hs(color);
    [json!(color), json!(rgb.map(whole)), json!(xy(rgb))]
}

/// `value` with so many places behind the point.
fn places(value: f64, places: usize) -> f64 {
    format!("{value:.places$}").parse().unwrap_or(value)
}

/// The whole number next to `value`, from the middle to the even one, as
/// Python rounds. 0 for what is none.
pub fn whole(value: f64) -> i64 {
    // Written and read, because a cast would say nothing about what is beyond.
    format!("{:.0}", value.round_ties_even())
        .parse()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // What the functions of the same names in `homeassistant/util/color.py`,
    // release 2026.5.2, give.
    #[test]
    fn a_colour_has_three_forms() {
        assert_eq!(
            json!(of_rgb([255.0, 100.0, 0.0])),
            json!([[23.529, 100.0], [255, 100, 0], [0.644, 0.347]])
        );
        assert_eq!(
            json!(of_rgb([0.0, 0.0, 0.0])),
            json!([[0.0, 0.0], [0, 0, 0], [0.0, 0.0]])
        );
        assert_eq!(
            json!(of_rgbw([200.0, 0.0, 40.0, 100.0])),
            json!([[348.271, 66.5], [200, 67, 93], [0.563, 0.284]])
        );
        assert_eq!(
            json!(of_kelvin(2700.0)),
            json!([[28.395, 65.723], [255, 167, 87], [0.525, 0.388]])
        );
        assert_eq!(
            json!(of_kelvin(9000.0)),
            json!([[222.461, 17.81], [210, 223, 255], [0.285, 0.293]])
        );
    }
}

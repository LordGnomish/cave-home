// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Colors in the forms Home Assistant shows them in.
//!
//! The formulas are those of `homeassistant/util/color.py`, release 2026.5.2
//! (Apache-2.0), with the names of the functions there. The approximation of
//! a white by its temperature is by Tanner Helland
//! (<http://www.tannerhelland.com/4435/convert-temperature-rgb-algorithm-code/>).

/// Hue from 0 to 360 and saturation from 0 to 100.
pub type HueSaturation = [f64; 2];
/// The place of a color in the CIE 1931 diagram.
pub type Xy = [f64; 2];
/// Red, green and blue from 0 to 255.
pub type Rgb = [u8; 3];

/// `value` as a whole number from 0 to 255, without what is behind its point.
fn byte(value: f64) -> u8 {
    let value = value.clamp(0.0, 255.0);
    (0..=u8::MAX)
        .rev()
        .find(|byte| f64::from(*byte) <= value)
        .unwrap_or(0)
}

fn round(value: f64, digits: usize) -> f64 {
    crate::text::rounded(value, digits)
}

/// The sum of `values`, each times its part.
fn sum(values: [f64; 3], parts: [f64; 3]) -> f64 {
    let products = values.into_iter().zip(parts);
    products.fold(0.0, |sum, (value, part)| {
        let product = value * part;
        sum + product
    })
}

/// `color_temperature_mired_to_kelvin` and back: the formula is the same.
pub fn mired(value: f64) -> f64 {
    (1_000_000.0 / value).floor()
}

/// `color_RGB_to_hs`
pub fn rgb_to_hs(rgb: [f64; 3]) -> HueSaturation {
    let [r, g, b] = rgb.map(|channel| channel / 255.0);
    let most = r.max(g).max(b);
    let least = r.min(g).min(b);
    let range = most - least;
    if range == 0.0 {
        return [0.0, 0.0];
    }
    let [rc, gc, bc] = [r, g, b].map(|channel| (most - channel) / range);
    // Exact: `most` is one of the three.
    let sector = if r >= most {
        bc - gc
    } else if g >= most {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    let hue = (sector / 6.0).rem_euclid(1.0);
    [round(hue * 360.0, 3), round(range / most * 100.0, 3)]
}

/// `color_hs_to_RGB`
pub fn hs_to_rgb(color: HueSaturation) -> Rgb {
    hsv_to_rgb(color, u8::MAX)
}

/// `color_hsv_to_RGB`, for a brightness from 0 to 255.
pub fn hsv_to_rgb([hue, saturation]: HueSaturation, brightness: u8) -> Rgb {
    let level = f64::from(brightness) / 255.0;
    let (hue, saturation) = (hue / 360.0 * 6.0, saturation / 100.0);
    let sector = hue.trunc();
    let place = hue - sector;
    let least = 1.0 - saturation;
    let falling = saturation.mul_add(-place, 1.0);
    let rising = saturation.mul_add(-(1.0 - place), 1.0);
    let channels = if saturation == 0.0 {
        [1.0; 3]
    } else {
        match byte(sector.rem_euclid(6.0)) {
            0 => [1.0, rising, least],
            1 => [falling, 1.0, least],
            2 => [least, 1.0, rising],
            3 => [least, falling, 1.0],
            4 => [rising, least, 1.0],
            _ => [1.0, least, falling],
        }
    };
    channels.map(|channel| byte((level * channel * 255.0).round_ties_even()))
}

/// `color_RGB_to_xy`
pub fn rgb_to_xy(rgb: Rgb) -> Xy {
    if rgb == [0; 3] {
        return [0.0, 0.0];
    }
    let linear = rgb.map(|channel| {
        let channel = f64::from(channel) / 255.0;
        if channel > 0.04045 {
            ((channel + 0.055) / (1.0 + 0.055)).powf(2.4)
        } else {
            channel / 12.92
        }
    });
    let parts = [
        [0.664_511, 0.154_324, 0.162_028],
        [0.283_881, 0.668_433, 0.047_685],
        [0.000_088, 0.072_310, 0.986_039],
    ];
    let [x, y, z] = parts.map(|parts| sum(linear, parts));
    let all = x + y + z;
    [round(x / all, 3), round(y / all, 3)]
}

/// `color_xy_to_RGB`, for the brightest light.
pub fn xy_to_rgb([x, y]: Xy) -> Rgb {
    let y = if y == 0.0 { 1e-11 } else { y };
    let big_x = (1.0 / y) * x;
    let big_z = (1.0 / y) * (1.0 - x - y);
    let linear = [
        [1.656_492, -0.354_851, -0.255_038],
        [-0.707_196, 1.655_397, 0.036_152],
        [0.051_713, -0.121_364, 1.011_530],
    ]
    .map(|parts| sum([big_x, 1.0, big_z], parts));
    let channels = linear.map(|channel| {
        let corrected = if channel <= 0.003_130_8 {
            12.92 * channel
        } else {
            let curved = 1.055 * channel.powf(1.0 / 2.4);
            curved - 0.055
        };
        corrected.max(0.0)
    });
    let most = channels.into_iter().fold(0.0, f64::max);
    channels.map(|channel| byte(if most > 1.0 { channel / most } else { channel } * 255.0))
}

/// `match_max_scale`: `output` as bright as `input`.
fn as_bright_as(input: &[u8], output: [f64; 3]) -> Rgb {
    let most_in = f64::from(input.iter().copied().max().unwrap_or(0));
    let most_out = output.into_iter().fold(0.0, f64::max);
    let factor = if most_out == 0.0 {
        0.0
    } else {
        most_in / most_out
    };
    output.map(|channel| byte((channel * factor).round_ties_even()))
}

/// `color_rgbw_to_rgb`
pub fn rgbw_to_rgb(rgbw: [u8; 4]) -> Rgb {
    let [r, g, b, w] = rgbw.map(f64::from);
    as_bright_as(&rgbw, [r + w, g + w, b + w])
}

/// `color_rgbww_to_rgb`, for a light whose whites are `min` and `max` Kelvin.
pub fn rgbww_to_rgb(rgbww: [u8; 5], min: u32, max: u32) -> Rgb {
    let [r, g, b, cold, warm] = rgbww.map(f64::from);
    let (warmest, coldest) = (mired(f64::from(min)), mired(f64::from(max)));
    let share = if cold + warm == 0.0 {
        0.5
    } else {
        warm / (cold + warm)
    };
    let temperature = share.mul_add(warmest - coldest, coldest);
    let kelvin = if temperature == 0.0 {
        0.0
    } else {
        mired(temperature)
    };
    let white = temperature_to_rgb(kelvin);
    let level = cold.max(warm) / 255.0;
    let sum = [(r, white[0]), (g, white[1]), (b, white[2])];
    as_bright_as(
        &rgbww,
        sum.map(|(channel, white)| white.mul_add(level, channel)),
    )
}

/// `color_temperature_to_rgb`
pub fn temperature_to_rgb(kelvin: f64) -> [f64; 3] {
    let hundreds = kelvin.clamp(1000.0, 40_000.0) / 100.0;
    let limit = |channel: f64| channel.clamp(0.0, 255.0);
    let red = if hundreds <= 66.0 {
        255.0
    } else {
        limit(329.698_727_446 * (hundreds - 60.0).powf(-0.133_204_759_2))
    };
    let green = limit(if hundreds <= 66.0 {
        99.470_802_586_1_f64.mul_add(hundreds.ln(), -161.119_568_166_1)
    } else {
        288.122_169_528_3 * (hundreds - 60.0).powf(-0.075_514_849_2)
    });
    let blue = if hundreds >= 66.0 {
        255.0
    } else if hundreds <= 19.0 {
        0.0
    } else {
        limit(138.517_731_223_1_f64.mul_add((hundreds - 10.0).ln(), -305.044_792_730_7))
    };
    [red, green, blue]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    /// A color, and what Home Assistant makes of it.
    #[derive(Deserialize)]
    struct Asked {
        rgb: Rgb,
        rgb_to_hs: HueSaturation,
        rgb_to_xy: Xy,
        hs: HueSaturation,
        hs_to_rgb: Rgb,
        xy: Xy,
        xy_to_rgb: Rgb,
        rgbw: [u8; 4],
        rgbw_to_rgb: Rgb,
        rgbww: [u8; 5],
        rgbww_to_rgb: Rgb,
        kelvin: u32,
        temperature_to_hs: HueSaturation,
    }

    #[test]
    fn colors_are_those_of_home_assistant() -> Result<(), serde_json::Error> {
        let asked: Vec<Asked> = serde_json::from_str(include_str!("../tests/data/colors.json"))?;
        assert_eq!(asked.len(), 500);
        for color in asked {
            // As texts, because what is meant is that nothing is different.
            let same = |one: [f64; 2], other: [f64; 2]| {
                assert_eq!(format!("{one:?}"), format!("{other:?}"));
            };
            same(rgb_to_hs(color.rgb.map(f64::from)), color.rgb_to_hs);
            same(rgb_to_xy(color.rgb), color.rgb_to_xy);
            assert_eq!(hs_to_rgb(color.hs), color.hs_to_rgb, "{:?}", color.hs);
            assert_eq!(xy_to_rgb(color.xy), color.xy_to_rgb, "{:?}", color.xy);
            assert_eq!(rgbw_to_rgb(color.rgbw), color.rgbw_to_rgb);
            let rgb = rgbww_to_rgb(color.rgbww, 2000, 6535);
            assert_eq!(rgb, color.rgbww_to_rgb, "{:?}", color.rgbww);
            let white = rgb_to_hs(temperature_to_rgb(f64::from(color.kelvin)));
            same(white, color.temperature_to_hs);
        }
        Ok(())
    }
}

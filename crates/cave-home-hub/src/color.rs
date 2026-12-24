// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Colours, from one way of writing them to another.
//!
//! The arithmetic is that of Home Assistant (`util/color.py`,
//! Apache-2.0), with its rounding, so that a lamp shows the same colour here as
//! there. The home uses it for what it asks of a light
//! ([`Color`](crate::command::Color)), an adapter for the states it reports.
//!
//! - RGB: red, green and blue, 0 to 255. RGBW has white as well, and RGBWW cold
//!   white and warm white.
//! - HS: the hue from 0 to 360 and the saturation from 0 to 100, to three
//!   places.
//! - XY: a point of the CIE 1931 colour space, both from 0 to 1, to three
//!   places.
//! - Kelvin: a white, the higher the colder. Some devices count in mired, a
//!   million by the kelvin.
//!
//! HS, XY and kelvin do not say how bright something is, and what is made of
//! them is at full brightness. Only [`kelvin_to_rgbww`] is told how bright the
//! light is to be.

mod names;

use names::NAMES;

/// The whites a light can show, in kelvin: its `min_color_temp_kelvin` and
/// `max_color_temp_kelvin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Whites {
    pub warmest: u32,
    pub coldest: u32,
}

/// Those of a light that does not say (`components/light/const.py`).
impl Default for Whites {
    fn default() -> Self {
        Self {
            warmest: 2000,
            coldest: 6535,
        }
    }
}

impl Whites {
    /// The coldest and the warmest in mired, which are the lowest and the
    /// highest number.
    const fn in_mired(self) -> (u32, u32) {
        (kelvin_to_mired(self.coldest), kelvin_to_mired(self.warmest))
    }
}

/// The colour called `name`, `dark sea green` say. The spaces and the size of
/// the letters do not matter.
#[must_use]
pub fn named(name: &str) -> Option<(u8, u8, u8)> {
    let name = name.replace(' ', "").to_lowercase();
    let place = NAMES
        .binary_search_by(|(known, _)| (*known).cmp(name.as_str()))
        .ok()?;
    let [_, red, green, blue] = NAMES[place].1.to_be_bytes();
    Some((red, green, blue))
}

#[must_use]
pub fn rgb_to_xy(red: u8, green: u8, blue: u8) -> (f64, f64) {
    if (red, green, blue) == (0, 0, 0) {
        return (0.0, 0.0);
    }
    let light = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value > 0.04045 {
            ((value + 0.055) / 1.055).powf(2.4)
        } else {
            value / 12.92
        }
    };
    let (red, green, blue) = (light(red), light(green), light(blue));
    let part = |of_red: f64, of_green: f64, of_blue: f64| {
        let parts = [red * of_red, green * of_green, blue * of_blue];
        parts.iter().sum::<f64>()
    };
    let x = part(0.664_511, 0.154_324, 0.162_028);
    let y = part(0.283_881, 0.668_433, 0.047_685);
    let z = part(0.000_088, 0.072_310, 0.986_039);
    let all = x + y + z;
    (to_places(x / all, 3), to_places(y / all, 3))
}

#[must_use]
pub fn xy_to_rgb(x: f64, y: f64) -> (u8, u8, u8) {
    let y = y.max(1e-11);
    let of_x = 1.0 / y * x;
    let of_z = 1.0 / y * (1.0 - x - y);
    let channel = |by_x: f64, by_y: f64, by_z: f64| {
        let linear = [of_x * by_x, by_y, of_z * by_z].iter().sum::<f64>();
        let value = if linear <= 0.003_130_8 {
            12.92 * linear
        } else {
            let value = 1.055 * linear.powf(1.0 / 2.4);
            value - 0.055
        };
        value.max(0.0)
    };
    let red = channel(1.656_492, -0.354_851, -0.255_038);
    let green = channel(-0.707_196, 1.655_397, 0.036_152);
    let blue = channel(0.051_713, -0.121_364, 1.011_530);
    // None of them is brighter than a light can be.
    let brightest = red.max(green).max(blue).max(1.0);
    let byte = |value: f64| to_byte(value / brightest * 255.0);
    (byte(red), byte(green), byte(blue))
}

#[must_use]
pub fn rgb_to_hs(red: u8, green: u8, blue: u8) -> (f64, f64) {
    channels_to_hs([red, green, blue].map(f64::from))
}

/// The hue and the saturation of red, green and blue, 0 to 255
/// (`colorsys.rgb_to_hsv` in Python).
fn channels_to_hs(channels: [f64; 3]) -> (f64, f64) {
    let [red, green, blue] = channels.map(|channel| channel / 255.0);
    let most = red.max(green).max(blue);
    let least = red.min(green).min(blue);
    let range = most - least;
    if range == 0.0 {
        return (0.0, 0.0);
    }
    let missing = [red, green, blue].map(|channel| (most - channel) / range);
    let [red_misses, green_misses, blue_misses] = missing;
    let sixth = if red_misses == 0.0 {
        blue_misses - green_misses
    } else if green_misses == 0.0 {
        2.0 + red_misses - blue_misses
    } else {
        4.0 + green_misses - red_misses
    };
    let hue = (sixth / 6.0).rem_euclid(1.0);
    (
        to_places(hue * 360.0, 3),
        to_places(range / most * 100.0, 3),
    )
}

#[must_use]
pub fn hs_to_rgb(hue: f64, saturation: f64) -> (u8, u8, u8) {
    let (sixths, saturation) = (hue / 360.0 * 6.0, saturation / 100.0);
    let sixth = whole(sixths);
    let (part, all) = (sixths - f64::from(sixth), 1.0);
    let less = |part: f64| {
        let missing = saturation * part;
        all - missing
    };
    let (least, falling, rising) = (less(1.0), less(part), less(1.0 - part));
    let (red, green, blue) = match sixth % 6 {
        0 => (all, rising, least),
        1 => (falling, all, least),
        2 => (least, all, rising),
        3 => (least, falling, all),
        4 => (rising, least, all),
        _ => (all, least, falling),
    };
    let byte = |channel: f64| to_byte((channel * 255.0).round_ties_even());
    (byte(red), byte(green), byte(blue))
}

#[must_use]
pub fn hs_to_xy(hue: f64, saturation: f64) -> (f64, f64) {
    let (red, green, blue) = hs_to_rgb(hue, saturation);
    rgb_to_xy(red, green, blue)
}

#[must_use]
pub fn xy_to_hs(x: f64, y: f64) -> (f64, f64) {
    let (red, green, blue) = xy_to_rgb(x, y);
    rgb_to_hs(red, green, blue)
}

/// What all three channels have goes to the white, and the brightest one stays
/// as bright as it was.
#[must_use]
pub fn rgb_to_rgbw(red: u8, green: u8, blue: u8) -> (u8, u8, u8, u8) {
    let white = red.min(green).min(blue);
    let colored = [red, green, blue].map(|channel| f64::from(channel - white));
    let [red_left, green_left, blue_left] = colored;
    let channels = [red_left, green_left, blue_left, f64::from(white)];
    as_bright_as(&[red, green, blue], channels).into()
}

#[must_use]
pub fn rgbw_to_rgb(red: u8, green: u8, blue: u8, white: u8) -> (u8, u8, u8) {
    let channels = [red, green, blue].map(|channel| f64::from(channel) + f64::from(white));
    as_bright_as(&[red, green, blue, white], channels).into()
}

/// As [`rgb_to_rgbw`], with as much of the cold white as of the warm one.
#[must_use]
pub fn rgb_to_rgbww(red: u8, green: u8, blue: u8, whites: Whites) -> (u8, u8, u8, u8, u8) {
    let given = [red, green, blue];
    let (coldest, warmest) = whites.in_mired();
    let range = f64::from(warmest) - f64::from(coldest);
    let middle = mired_to_kelvin(f64::from(coldest) + range / 2.0);
    let white = kelvin_to_channels(middle);
    let level = |(channel, white): (u8, f64)| {
        if white == 0.0 {
            0.0
        } else {
            f64::from(channel) / white
        }
    };
    let level = given.into_iter().zip(white).map(level);
    let level = level.fold(f64::INFINITY, f64::min);
    let left = |place: usize| {
        let of_white = white[place] * level;
        f64::from(given[place]) - of_white
    };
    let white = (level * 255.0).round_ties_even();
    let channels = [left(0), left(1), left(2), white, white];
    as_bright_as(&given, channels).into()
}

#[must_use]
pub fn rgbww_to_rgb(
    red: u8,
    green: u8,
    blue: u8,
    cold: u8,
    warm: u8,
    whites: Whites,
) -> (u8, u8, u8) {
    let (coldest, warmest) = whites.in_mired();
    let range = f64::from(warmest) - f64::from(coldest);
    let both = f64::from(cold) + f64::from(warm);
    let ratio = if both == 0.0 {
        0.5
    } else {
        f64::from(warm) / both
    };
    let of_warm = ratio * range;
    let white = kelvin_to_channels(mired_to_kelvin(f64::from(coldest) + of_warm));
    let level = f64::from(cold.max(warm)) / 255.0;
    let with_white = |(channel, white): (u8, f64)| {
        let of_white = white * level;
        f64::from(channel) + of_white
    };
    let mut channels = [red, green, blue].into_iter().zip(white).map(with_white);
    let channels = std::array::from_fn(|_| channels.next().unwrap_or_default());
    as_bright_as(&[red, green, blue, cold, warm], channels).into()
}

/// The hue and the saturation of a white of `kelvin`, by an approximation of
/// T. Helland.
#[must_use]
pub fn kelvin_to_hs(kelvin: u32) -> (f64, f64) {
    channels_to_hs(kelvin_to_channels(kelvin))
}

/// A white of `kelvin` with the cold and the warm lamps of a light, as bright
/// as `brightness`. What is warmer or colder than they are is one of them, and a
/// light with only one white has it in its warm lamps.
#[must_use]
pub fn kelvin_to_rgbww(kelvin: u32, brightness: u8, whites: Whites) -> (u8, u8, u8, u8, u8) {
    let (coldest, warmest) = whites.in_mired();
    let mired = f64::from(kelvin_to_mired(kelvin));
    let range = f64::from(warmest) - f64::from(coldest);
    // Lamps of one white alone are the warm ones.
    let ratio = if range == 0.0 {
        0.0
    } else {
        (f64::from(warmest) - mired) / range
    };
    let all = f64::from(brightness);
    let cold = (ratio * all).clamp(0.0, all);
    let byte = |value: f64| to_byte(value.round_ties_even());
    (0, 0, 0, byte(cold), byte(all - cold))
}

/// The white that is next to a colour, by an approximation of C. S. `McCamy`
/// (<https://doi.org/10.1002/col.5080170211>).
///
/// It is good from 2000 to 10,000 kelvin. Where it has no answer, at a `y` of
/// 0.1858, this is `u32::MAX`.
#[must_use]
pub fn xy_to_kelvin(x: f64, y: f64) -> u32 {
    let above = 0.1858 - y;
    if above == 0.0 {
        return u32::MAX;
    }
    let slope = (x - 0.332) / above;
    let terms = [
        437.0 * slope.powi(3),
        3601.0 * slope.powi(2),
        6861.0 * slope,
        5517.0,
    ];
    whole(terms.iter().sum()).max(1)
}

/// `u32::MAX` for 0, which is no temperature.
#[must_use]
pub const fn kelvin_to_mired(kelvin: u32) -> u32 {
    match 1_000_000_u32.checked_div(kelvin) {
        Some(mired) => mired,
        None => u32::MAX,
    }
}

#[must_use]
pub fn mired_to_kelvin(mired: f64) -> u32 {
    whole(1_000_000.0 / mired)
}

/// Red, green and blue of a white, 0 to 255 and not rounded.
fn kelvin_to_channels(kelvin: u32) -> [f64; 3] {
    let hundreds = f64::from(kelvin.clamp(1000, 40_000)) / 100.0;
    let warm = hundreds <= 66.0;
    let red = if warm {
        255.0
    } else {
        329.698_727_446 * (hundreds - 60.0).powf(-0.133_204_759_2)
    };
    let green = if warm {
        let green = 99.470_802_586_1 * hundreds.ln();
        green - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (hundreds - 60.0).powf(-0.075_514_849_2)
    };
    let blue = if hundreds >= 66.0 {
        255.0
    } else if hundreds <= 19.0 {
        0.0
    } else {
        let blue = 138.517_731_223_1 * (hundreds - 10.0).ln();
        blue - 305.044_792_730_7
    };
    [red, green, blue].map(|channel: f64| channel.clamp(0.0, 255.0))
}

/// `channels`, all brighter or darker by the same factor, so that the brightest
/// one is as bright as the brightest of `given`.
fn as_bright_as<const N: usize>(given: &[u8], channels: [f64; N]) -> [u8; N] {
    let wanted = given.iter().copied().max().unwrap_or_default();
    let brightest = channels.iter().copied().fold(0.0, f64::max);
    let factor = if brightest == 0.0 {
        0.0
    } else {
        f64::from(wanted) / brightest
    };
    channels.map(|channel| to_byte((channel * factor).round_ties_even()))
}

/// `value` to `places` behind the point, as `round` in Python has it: from the
/// number as it is in memory, which is not always the one that is printed.
fn to_places(value: f64, places: usize) -> f64 {
    format!("{value:.places$}").parse().unwrap_or(value)
}

/// `value` without what is behind the point, 0 or 255 if it is beyond.
fn to_byte(value: f64) -> u8 {
    u8::try_from(whole(value)).unwrap_or(u8::MAX)
}

/// `value` without what is behind the point. What is less than 0 or no number
/// is 0, and what is too large is as large as it gets.
pub(crate) fn whole(value: f64) -> u32 {
    let bits = (0..u32::BITS).rev().map(|place| 1 << place);
    bits.fold(0, |whole, bit| {
        if f64::from(whole | bit) <= value {
            whole | bit
        } else {
            whole
        }
    })
}

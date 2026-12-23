// SPDX-License-Identifier: Apache-2.0
//! Lights: what they can do, and what a message says about one.

use crate::output::Output;
use serde_json::{Map, Value};
use std::ops::RangeInclusive;

/// Brightness and saturation, in percent.
pub const PERCENT: RangeInclusive<u16> = 0..=100;
/// White temperature in mireds, from cold to warm.
pub const WHITE_TEMPERATURE: RangeInclusive<u16> = 153..=500;
/// Hue in degrees. The page Lights ends at 359, Commands at 360.
pub const HUE: RangeInclusive<u16> = 0..=360;

/// The light of a device, as far as it has said what it is like.
///
/// A device has one light at most here, whatever else it switches. Two lights
/// in one device (`SetOption37` from 128 on) and channels that are lights of
/// their own (`SetOption68`) are not described in the documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    /// The output that switches it. On a device with relays as well it is the
    /// last one, because relays are numbered first (documentation, Commands,
    /// `Channel<x>`, and Home-Assistant).
    pub output: Output,
    /// What it can do.
    pub kind: LightKind,
    /// In percent. Kept while the light is off.
    pub brightness: Option<u8>,
    /// The temperature of its white in mireds, from 153 (cold) to 500 (warm).
    pub white_temperature: Option<u16>,
    /// `None` while it shows white from channels of their own.
    pub color: Option<Color>,
    /// The brightness of the channel for white, in percent.
    pub white: Option<u8>,
}

/// What a light can do: the five types of the documentation (Lights, "Light
/// Types").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightKind {
    /// Brightness only. One channel.
    Dimmable,
    /// White from cold to warm. Two channels.
    Cct,
    /// Colors. Three channels.
    Rgb,
    /// Colors, and a channel for white. Four channels.
    Rgbw,
    /// Colors, and white from cold to warm. Five channels.
    RgbCct,
}

impl LightKind {
    /// Whether it can show colors.
    #[must_use]
    pub const fn has_color(self) -> bool {
        matches!(self, Self::Rgb | Self::Rgbw | Self::RgbCct)
    }

    /// Whether its white can be colder and warmer.
    #[must_use]
    pub const fn has_white_temperature(self) -> bool {
        matches!(self, Self::Cct | Self::RgbCct)
    }

    /// Whether it has white next to its colors.
    #[must_use]
    pub const fn has_white(self) -> bool {
        matches!(self, Self::Rgbw | Self::RgbCct)
    }

    /// The type with this many channels.
    const fn with_channels(channels: usize) -> Self {
        match channels {
            0 | 1 => Self::Dimmable,
            2 => Self::Cct,
            3 => Self::Rgb,
            4 => Self::Rgbw,
            _ => Self::RgbCct,
        }
    }

    /// The type that can do this. White alone is not enough to tell: on a
    /// light without colors it is the brightness.
    const fn that_has(color: bool, white_temperature: bool, white: bool) -> Self {
        match (color, white_temperature, white) {
            (false, false, _) => Self::Dimmable,
            (false, true, _) => Self::Cct,
            (true, false, false) => Self::Rgb,
            (true, false, true) => Self::Rgbw,
            (true, true, _) => Self::RgbCct,
        }
    }

    /// The type that can do what either can do.
    const fn and(self, other: Self) -> Self {
        Self::that_has(
            self.has_color() || other.has_color(),
            self.has_white_temperature() || other.has_white_temperature(),
            self.has_white() || other.has_white(),
        )
    }
}

/// A color on the color wheel. How bright it is, is the brightness of the
/// light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    /// In degrees, 0 to 360: 0 is red, 120 green, 240 blue.
    pub hue: u16,
    /// In percent: 0 is white, 100 the pure color.
    pub saturation: u8,
}

impl Color {
    /// The color of a red, a green and a blue channel, `None` when all are
    /// dark. A color at half the brightness is the same color.
    fn of_channels([red, green, blue]: [u8; 3]) -> Option<Self> {
        let [red, green, blue] = [red, green, blue].map(i32::from);
        let brightest = red.max(green).max(blue);
        let range = brightest - red.min(green).min(blue);
        if brightest == 0 {
            return None;
        }
        let hue = if range == 0 {
            0
        } else {
            // Sixty degrees for each sixth of the wheel, times `range`.
            let degrees = if brightest == red {
                60 * (green - blue)
            } else if brightest == green {
                60 * (blue - red) + 120 * range
            } else {
                60 * (red - green) + 240 * range
            };
            rounded(degrees.rem_euclid(360 * range), range) % 360
        };
        Some(Self {
            hue: u16::try_from(hue).ok()?,
            saturation: u8::try_from(rounded(100 * range, brightest)).ok()?,
        })
    }
}

/// `dividend / divisor` for numbers that are not negative.
const fn rounded(dividend: i32, divisor: i32) -> i32 {
    (2 * dividend + divisor) / (2 * divisor)
}

/// What one message says about a light.
#[derive(Clone, Copy, Debug, Default)]
pub struct LightReport {
    kind: Option<LightKind>,
    brightness: Option<u8>,
    white_temperature: Option<u16>,
    shows: Option<Shown>,
    white: Option<u8>,
}

#[derive(Clone, Copy, Debug)]
enum Shown {
    Color(Color),
    White,
}

impl LightReport {
    /// What is said about a light among `values`. A value that is not as
    /// documented is left out.
    pub fn read(values: &Map<String, Value>) -> Self {
        let number = |name: &str, range: RangeInclusive<u16>| {
            let number = u16::try_from(values.get(name)?.as_u64()?).ok()?;
            range.contains(&number).then_some(number)
        };
        let percent = |name| number(name, PERCENT).and_then(|number| u8::try_from(number).ok());
        let text = |name: &str| values.get(name).and_then(Value::as_str);

        let color = text("HSBColor").and_then(hue_saturation_brightness);
        let channels = text("Color").and_then(channels);
        let brightness = percent("Dimmer").or_else(|| color.map(|(_, brightness)| brightness));
        let white_temperature = number("CT", WHITE_TEMPERATURE);
        let white = percent("White");

        let by_channels = channels
            .as_ref()
            .map(|channels| LightKind::with_channels(channels.len()));
        let is_said = brightness.is_some() || white_temperature.is_some() || white.is_some();
        let by_values = is_said.then(|| {
            LightKind::that_has(
                color.is_some(),
                white_temperature.is_some(),
                white.is_some(),
            )
        });
        Self {
            kind: match (by_channels, by_values) {
                (Some(one), Some(other)) => Some(one.and(other)),
                (one, other) => one.or(other),
            },
            brightness,
            white_temperature,
            shows: shown(channels.as_deref(), color.map(|(color, _)| color)),
            white,
        }
    }

    /// Whether anything is said about a light.
    pub const fn is_empty(&self) -> bool {
        self.kind.is_none()
    }

    /// The light after this report. What is not said is as it was before.
    pub fn after(&self, before: Option<Light>) -> Option<Light> {
        let Some(kind) = self.kind else {
            return before;
        };
        let before = before.unwrap_or(Light {
            output: Output::FIRST,
            kind,
            brightness: None,
            white_temperature: None,
            color: None,
            white: None,
        });
        Some(Light {
            output: before.output,
            kind: before.kind.and(kind),
            brightness: self.brightness.or(before.brightness),
            white_temperature: self.white_temperature.or(before.white_temperature),
            color: match self.shows {
                Some(Shown::Color(color)) => Some(color),
                Some(Shown::White) => None,
                None => before.color,
            },
            white: self.white.or(before.white),
        })
    }
}

/// What a light shows, from its `channels` and from the `color` it names.
/// The channels tell white from color; hue and saturation are more exact
/// where they are named.
fn shown(channels: Option<&[u8]>, color: Option<Color>) -> Option<Shown> {
    let Some(&[red, green, blue, ref white @ ..]) = channels else {
        return color.map(Shown::Color);
    };
    match Color::of_channels([red, green, blue]) {
        Some(from_channels) => Some(Shown::Color(color.unwrap_or(from_channels))),
        None if white.iter().any(|channel| *channel > 0) => Some(Shown::White),
        // All channels are dark, which says nothing about the color.
        None => None,
    }
}

/// `HSBColor`: hue, saturation and brightness.
fn hue_saturation_brightness(text: &str) -> Option<(Color, u8)> {
    let mut numbers = text.split(',').map(|number| number.trim().parse().ok());
    let mut next = |range: RangeInclusive<u16>| {
        let number = numbers.next()??;
        range.contains(&number).then_some(number)
    };
    let (hue, saturation, brightness) = (next(HUE)?, next(PERCENT)?, next(PERCENT)?);
    if numbers.next().is_some() {
        return None;
    }
    let color = Color {
        hue,
        saturation: u8::try_from(saturation).ok()?,
    };
    Some((color, u8::try_from(brightness).ok()?))
}

/// The channels in a `Color`, one to five of them: two hexadecimal digits for
/// each, or decimal numbers with commas in between (`SetOption17`).
fn channels(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    let is_hexadecimal =
        digits.len() % 2 == 0 && digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    let channels: Option<Vec<u8>> = if is_hexadecimal {
        let digits: Option<Vec<u32>> = digits.chars().map(|digit| digit.to_digit(16)).collect();
        digits?
            .chunks(2)
            .map(|pair| u8::try_from(pair.iter().fold(0, |sum, digit| 16 * sum + digit)).ok())
            .collect()
    } else {
        text.split(',')
            .map(|number| number.trim().parse().ok())
            .collect()
    };
    channels.filter(|channels| (1..=5).contains(&channels.len()))
}

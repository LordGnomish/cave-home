// SPDX-License-Identifier: Apache-2.0
//! The colours of the pages, all from the one accent colour of a
//! [`crate::theme::Theme`].
//!
//! A household may choose any accent colour, a pale yellow or a dark blue.
//! So no text is ever written in it: the accent fills the round field behind
//! the icon of a lamp that is on and the main button of a page, tints the
//! tile, and black or white stands on it, whichever is easier to read. Text
//! has its own two colours. With every accent they keep the contrast WCAG 2.2
//! asks for at level AA, 4.5 for text (1.4.3) and 3 for the edge of a control
//! (1.4.11); tests/look.rs goes through the colour cube.

use crate::theme::Mode;
use std::fmt;

/// A colour, in the sRGB values a browser takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    red: u8,
    green: u8,
    blue: u8,
}

/// `#rrggbb`, in small letters.
impl fmt::Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }
}

impl Colour {
    /// A colour from its three parts.
    #[must_use]
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// The colour `#rrggbb` stands for, `None` if `text` is something else.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let part = |from: usize| u8::from_str_radix(&digits[from..from + 2], 16).ok();
        Some(Self::new(part(0)?, part(2)?, part(4)?))
    }

    /// Red, green and blue.
    #[must_use]
    pub const fn parts(self) -> [u8; 3] {
        [self.red, self.green, self.blue]
    }

    /// The contrast ratio of two colours, 1 to 21 (WCAG 2.2, "contrast
    /// ratio").
    #[must_use]
    pub fn contrast(self, other: Self) -> f64 {
        let (one, two) = (self.luminance(), other.luminance());
        (one.max(two) + 0.05) / (one.min(two) + 0.05)
    }

    /// WCAG 2.2, "relative luminance".
    fn luminance(self) -> f64 {
        let linear = |part: u8| {
            let part = f64::from(part) / 255.0;
            if part <= 0.040_45 {
                part / 12.92
            } else {
                ((part + 0.055) / 1.055).powf(2.4)
            }
        };
        0.0722f64.mul_add(
            linear(self.blue),
            0.2126f64.mul_add(linear(self.red), 0.7152 * linear(self.green)),
        )
    }

    /// `percent` parts of this colour in 100, the rest of `other`.
    fn mixed(self, percent: u8, other: Self) -> Self {
        let part = |this: u8, other: u8| {
            let sum = u32::from(this) * u32::from(percent)
                + u32::from(other) * (100 - u32::from(percent));
            // Between the two parts, so it is a byte.
            u8::try_from((sum + 50) / 100).unwrap_or(u8::MAX)
        };
        Self::new(
            part(self.red, other.red),
            part(self.green, other.green),
            part(self.blue, other.blue),
        )
    }
}

/// The whites of a light, from the warmest over the plain one to the coldest,
/// as they look on a page. They stand behind a slider, and nobody has to read
/// anything on them.
pub(crate) const WHITES: [Colour; 3] = [
    Colour::new(0xff, 0xb0, 0x66),
    Colour::new(0xff, 0xff, 0xff),
    Colour::new(0xb4, 0xd0, 0xff),
];

/// The colours for the sun, the battery and the grid in the picture of the energy.
/// They are not the accent of the home: somebody who sees no red or no green tells
/// them apart as well, on a tile and on a page, in the light and in the dark look.
/// Nobody has to read anything on them, and the numbers are in a table.
pub(crate) const fn sources(mode: Mode) -> [Colour; 3] {
    match mode {
        Mode::Light => [
            Colour::new(0xf4, 0x72, 0x30),
            Colour::new(0x00, 0xb8, 0x94),
            Colour::new(0x25, 0x7d, 0xe0),
        ],
        Mode::Dark => [
            Colour::new(0xe7, 0x66, 0x24),
            Colour::new(0x00, 0xa8, 0x88),
            Colour::new(0x33, 0x8c, 0xed),
        ],
    }
}

/// How much of the accent colour is in the tile of something that is on, in
/// 100. More of it, and the quiet text on the tile of a home with a black or a
/// white accent becomes hard to read.
const TINT: u8 = 16;

/// The red of a danger, by day and by night.
const ALARM: Colour = Colour::new(0xb3, 0x00, 0x1b);

/// The colours of the pages in the light or in the dark look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Behind everything.
    pub page: Colour,
    /// A tile, a card.
    pub tile: Colour,
    /// The tile of something that is on or open.
    pub tile_on: Colour,
    /// A button, the round field behind an icon.
    pub well: Colour,
    /// The edge of a tile. It is an ornament: nothing depends on seeing it.
    pub line: Colour,
    /// The edge of a control.
    pub edge: Colour,
    /// Text.
    pub ink: Colour,
    /// Text that stands back, and icons.
    pub quiet: Colour,
    /// The colour of the household.
    pub accent: Colour,
    /// What stands on the accent colour: black or white.
    pub on_accent: Colour,
    /// Behind a danger. It is red whatever the colour of the household is.
    pub alarm: Colour,
    /// What stands on that.
    pub on_alarm: Colour,
}

impl Palette {
    /// The colours for an accent colour in one of the two looks.
    #[must_use]
    pub fn new(accent: Colour, mode: Mode) -> Self {
        let black = Colour::new(0, 0, 0);
        let white = Colour::new(0xff, 0xff, 0xff);
        let on_accent = if accent.contrast(black) >= accent.contrast(white) {
            black
        } else {
            white
        };
        match mode {
            Mode::Light => {
                let tile = white;
                Self {
                    page: Colour::new(0xf5, 0xf2, 0xec),
                    tile,
                    tile_on: accent.mixed(TINT, tile),
                    well: Colour::new(0xec, 0xe7, 0xdd),
                    line: Colour::new(0xe0, 0xda, 0xcd),
                    edge: Colour::new(0x7d, 0x74, 0x64),
                    ink: Colour::new(0x1f, 0x1b, 0x16),
                    quiet: Colour::new(0x57, 0x4f, 0x43),
                    accent,
                    on_accent,
                    alarm: ALARM,
                    on_alarm: white,
                }
            }
            Mode::Dark => {
                let tile = Colour::new(0x22, 0x1e, 0x19);
                Self {
                    page: Colour::new(0x16, 0x13, 0x10),
                    tile,
                    tile_on: accent.mixed(TINT, tile),
                    well: Colour::new(0x31, 0x2b, 0x24),
                    line: Colour::new(0x3a, 0x33, 0x2a),
                    edge: Colour::new(0x97, 0x8d, 0x7d),
                    ink: Colour::new(0xf4, 0xef, 0xe7),
                    quiet: Colour::new(0xc2, 0xb9, 0xab),
                    accent,
                    on_accent,
                    alarm: ALARM,
                    on_alarm: white,
                }
            }
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Theme / branding model + responsive breakpoint hints.
//!
//! Pure layout maths — no rendering. The colours of the pages come from the
//! accent colour of a [`Theme`] ([`crate::palette`]); [`Breakpoint`] says how
//! many columns of tiles there are at a width, and assets/portal.css follows it.

use crate::label::Lang;
use crate::palette::{Colour, Palette};
use crate::words;

/// A named viewport class. Boundaries are first-party defaults chosen for a
/// touch-first home dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breakpoint {
    /// Phone-width (the mobile companion or a narrow Portal window).
    Mobile,
    /// Tablet-width (the common kitchen wall-panel).
    Tablet,
    /// Desktop / large wall-display width.
    Desktop,
}

impl Breakpoint {
    /// Classify a viewport width (CSS pixels) into a breakpoint.
    /// `< 600` mobile, `< 1024` tablet, otherwise desktop.
    #[must_use]
    pub const fn from_width(px: u32) -> Self {
        if px < 600 {
            Self::Mobile
        } else if px < 1024 {
            Self::Tablet
        } else {
            Self::Desktop
        }
    }

    /// How many dashboard card columns to render at this breakpoint. One column
    /// on a phone keeps tap-targets large for the headline persona.
    #[must_use]
    pub const fn columns(self) -> u8 {
        match self {
            Self::Mobile => 1,
            Self::Tablet => 2,
            Self::Desktop => 4,
        }
    }
}

/// Light vs dark base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Light base.
    Light,
    /// Dark base.
    Dark,
}

/// A theme: a base mode, an accent colour, and a home/brand name shown in the
/// header. Colours are validated hex strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Display name in the header ("Our home").
    pub brand: String,
    /// Light or dark base.
    pub mode: Mode,
    /// Accent colour as a `#rrggbb` hex string.
    accent: String,
}

/// Why a theme could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeError {
    /// The accent colour was not a `#rrggbb` string.
    BadAccentHex,
    /// The brand name was empty or whitespace.
    EmptyBrand,
}

impl Theme {
    /// Build a theme, validating the accent hex (`#rrggbb`) and brand name.
    ///
    /// # Errors
    /// Returns [`ThemeError`] if the accent is not a 6-digit hex colour or the
    /// brand name is blank.
    pub fn new(
        brand: impl Into<String>,
        mode: Mode,
        accent: impl Into<String>,
    ) -> Result<Self, ThemeError> {
        let brand = brand.into();
        if brand.trim().is_empty() {
            return Err(ThemeError::EmptyBrand);
        }
        let accent = accent.into();
        if !is_hex_color(&accent) {
            return Err(ThemeError::BadAccentHex);
        }
        Ok(Self {
            brand,
            mode,
            accent,
        })
    }

    /// The validated accent colour.
    #[must_use]
    pub fn accent(&self) -> &str {
        &self.accent
    }

    /// The colours of the pages in the light or in the dark look.
    ///
    /// The device decides which of the two is shown, not [`Theme::mode`].
    #[must_use]
    pub fn palette(&self, mode: Mode) -> Palette {
        // `accent` is checked wherever a theme is made, so it is a colour.
        let accent = Colour::from_hex(&self.accent).unwrap_or(DEFAULT_ACCENT);
        Palette::new(accent, mode)
    }

    /// The default cave-home theme: a friendly dark base with a warm accent.
    #[must_use]
    pub fn cave_home_default() -> Self {
        Self::default_in(Lang::En)
    }

    /// The default theme, with the name of a home that nobody has named in
    /// the language of the reader.
    #[must_use]
    pub fn default_in(lang: Lang) -> Self {
        Self {
            brand: words::OUR_HOME.text(lang).to_string(),
            mode: Mode::Dark,
            accent: DEFAULT_ACCENT.to_string(),
        }
    }
}

/// The accent colour of a home that has not chosen one: a lamp in the evening.
const DEFAULT_ACCENT: Colour = Colour::new(0xff, 0xb0, 0x00);

fn is_hex_color(s: &str) -> bool {
    Colour::from_hex(s).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_classify_widths() {
        assert_eq!(Breakpoint::from_width(360), Breakpoint::Mobile);
        assert_eq!(Breakpoint::from_width(599), Breakpoint::Mobile);
        assert_eq!(Breakpoint::from_width(600), Breakpoint::Tablet);
        assert_eq!(Breakpoint::from_width(1023), Breakpoint::Tablet);
        assert_eq!(Breakpoint::from_width(1024), Breakpoint::Desktop);
        assert_eq!(Breakpoint::from_width(2560), Breakpoint::Desktop);
    }

    #[test]
    fn columns_grow_with_width() {
        assert_eq!(Breakpoint::Mobile.columns(), 1);
        assert_eq!(Breakpoint::Tablet.columns(), 2);
        assert_eq!(Breakpoint::Desktop.columns(), 4);
        assert!(Breakpoint::Mobile.columns() < Breakpoint::Desktop.columns());
    }

    #[test]
    fn valid_theme_builds() -> Result<(), ThemeError> {
        let t = Theme::new("Our home", Mode::Dark, "#ffb000")?;
        assert_eq!(t.brand, "Our home");
        assert_eq!(t.accent(), "#ffb000");
        assert_eq!(t.mode, Mode::Dark);
        Ok(())
    }

    #[test]
    fn bad_accent_rejected() {
        assert_eq!(
            Theme::new("Home", Mode::Light, "ffb000"),
            Err(ThemeError::BadAccentHex)
        );
        assert_eq!(
            Theme::new("Home", Mode::Light, "#fff"),
            Err(ThemeError::BadAccentHex)
        );
        assert_eq!(
            Theme::new("Home", Mode::Light, "#gggggg"),
            Err(ThemeError::BadAccentHex)
        );
    }

    #[test]
    fn blank_brand_rejected() {
        assert_eq!(
            Theme::new("  ", Mode::Light, "#ffffff"),
            Err(ThemeError::EmptyBrand)
        );
    }

    #[test]
    fn default_theme_is_valid() {
        let t = Theme::cave_home_default();
        assert!(is_hex_color(t.accent()));
        assert_ne!(t.brand, "");
    }
}

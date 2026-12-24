// SPDX-License-Identifier: Apache-2.0
//! The colours of the pages: whatever accent colour a household chooses, the
//! text can be read, by day and by night.
//!
//! WCAG 2.2: 1.4.3 asks for a contrast of 4.5 between text and what is behind
//! it, 1.4.11 for 3 between a control and what is around it.

use cave_home_portal::palette::{Colour, Palette};
use cave_home_portal::theme::{Mode, Theme, ThemeError};

const TEXT: f64 = 4.5;
const CONTROL: f64 = 3.0;

/// Accent colours from all over the cube, its corners included.
fn accents() -> impl Iterator<Item = Colour> {
    let steps = [0, 32, 64, 96, 128, 160, 192, 224, 255];
    steps.into_iter().flat_map(move |red| {
        steps.into_iter().flat_map(move |green| {
            steps
                .into_iter()
                .map(move |blue| Colour::new(red, green, blue))
        })
    })
}

#[test]
fn contrast_is_what_wcag_defines() {
    let black = Colour::new(0, 0, 0);
    let white = Colour::new(255, 255, 255);
    // The two ends of the definition of "contrast ratio".
    assert!((black.contrast(white) - 21.0).abs() < 1e-9);
    assert!((white.contrast(white) - 1.0).abs() < 1e-9);
    // The order does not matter.
    let grey = Colour::new(118, 118, 118);
    assert!((grey.contrast(white) - white.contrast(grey)).abs() < 1e-12);
    // #767676 is the lightest grey that is readable on white.
    assert!(grey.contrast(white) >= TEXT);
    assert!(Colour::new(119, 119, 119).contrast(white) < TEXT);
}

#[test]
fn text_can_be_read_with_every_accent_colour_by_day_and_by_night() {
    for accent in accents() {
        for mode in [Mode::Light, Mode::Dark] {
            let look = Palette::new(accent, mode);
            let behind = [
                ("page", look.page),
                ("tile", look.tile),
                ("tile that is on", look.tile_on),
                ("well", look.well),
            ];
            for (name, surface) in behind {
                for (kind, text) in [("ink", look.ink), ("quiet", look.quiet)] {
                    let contrast = text.contrast(surface);
                    assert!(
                        contrast >= TEXT,
                        "{accent} {mode:?}: {kind} on {name} has {contrast:.2}"
                    );
                }
            }
            let contrast = look.on_accent.contrast(look.accent);
            assert!(contrast >= TEXT, "{accent} {mode:?}: {contrast:.2}");
            let contrast = look.on_alarm.contrast(look.alarm);
            assert!(contrast >= TEXT, "{accent} {mode:?}: {contrast:.2}");
        }
    }
}

#[test]
fn the_edge_of_a_control_can_be_seen_with_every_accent_colour() {
    for accent in accents() {
        for mode in [Mode::Light, Mode::Dark] {
            let look = Palette::new(accent, mode);
            for surface in [look.page, look.tile, look.tile_on, look.well] {
                let contrast = look.edge.contrast(surface);
                assert!(contrast >= CONTROL, "{accent} {mode:?}: {contrast:.2}");
            }
        }
    }
}

#[test]
fn the_accent_is_the_one_of_the_theme() -> Result<(), ThemeError> {
    let theme = Theme::new("Home", Mode::Light, "#1E90ff")?;
    for mode in [Mode::Light, Mode::Dark] {
        assert_eq!(theme.palette(mode).accent, Colour::new(0x1e, 0x90, 0xff));
    }
    assert_ne!(
        theme.palette(Mode::Light).page,
        theme.palette(Mode::Dark).page
    );
    Ok(())
}

#[test]
fn a_colour_is_written_as_six_digits() {
    assert_eq!(Colour::new(0, 9, 255).to_string(), "#0009ff");
    assert_eq!(
        Colour::from_hex("#0009FF"),
        Some(Colour::new(0, 9, 255)),
        "capital letters are the same colour"
    );
    for wrong in [
        "0009ff", "#0009f", "#0009ff0", "#+009ff", "#00g9ff", "", "#äöü",
    ] {
        assert_eq!(Colour::from_hex(wrong), None, "{wrong:?}");
    }
}

/// The default name of a home is a text like any other: nobody has chosen it.
#[test]
fn a_home_nobody_named_has_a_name_in_every_language() {
    use cave_home_portal::label::Lang;
    let names = Lang::ALL.map(|lang| Theme::default_in(lang).brand);
    assert_eq!(names, ["Our home", "Unser Zuhause", "Evimiz"]);
    assert_eq!(Theme::default_in(Lang::En), Theme::cave_home_default());
}

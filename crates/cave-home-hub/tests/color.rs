// SPDX-License-Identifier: Apache-2.0
//! Colours from one way of writing them to another.
//!
//! The expected values are what the functions of Home Assistant
//! (`util/color.py`) answer, those of the release in `parity.manifest.toml`.

use cave_home_hub::color::{
    Whites, hs_to_rgb, hs_to_xy, kelvin_to_hs, kelvin_to_mired, kelvin_to_rgbww, mired_to_kelvin,
    named, rgb_to_hs, rgb_to_rgbw, rgb_to_rgbww, rgb_to_xy, rgbw_to_rgb, rgbww_to_rgb, xy_to_hs,
    xy_to_kelvin, xy_to_rgb,
};

/// The whites of a light that does not say, and those of another one.
const USUAL: Whites = Whites {
    warmest: 2000,
    coldest: 6535,
};
const OTHER: Whites = Whites {
    warmest: 2702,
    coldest: 6500,
};

#[test]
fn red_green_and_blue_as_a_point_of_the_colour_space() {
    let cases = [
        ((255, 0, 0), (0.701, 0.299)),
        ((0, 0, 255), (0.136, 0.04)),
        ((255, 255, 255), (0.323, 0.329)),
        ((0, 0, 0), (0.0, 0.0)),
        ((255, 136, 0), (0.601, 0.384)),
        ((18, 52, 86), (0.165, 0.197)),
        ((1, 2, 3), (0.231, 0.279)),
    ];
    for (given, expected) in cases {
        let (r, g, b) = given;
        assert_eq!(rgb_to_xy(r, g, b), expected, "{given:?}");
    }
}

#[test]
fn red_green_and_blue_as_hue_and_saturation() {
    let cases = [
        ((255, 0, 0), (0.0, 100.0)),
        ((0, 0, 255), (240.0, 100.0)),
        ((255, 255, 255), (0.0, 0.0)),
        ((0, 0, 0), (0.0, 0.0)),
        ((255, 136, 0), (32.0, 100.0)),
        ((18, 52, 86), (210.0, 79.07)),
        ((1, 2, 3), (210.0, 66.667)),
    ];
    for (given, expected) in cases {
        let (r, g, b) = given;
        assert_eq!(rgb_to_hs(r, g, b), expected, "{given:?}");
    }
}

#[test]
fn hue_and_saturation_as_red_green_and_blue_and_as_a_point() {
    let cases = [
        ((0.0, 0.0), (255, 255, 255), (0.323, 0.329)),
        ((0.0, 100.0), (255, 0, 0), (0.701, 0.299)),
        ((30.5, 62.25), (255, 177, 96), (0.507, 0.394)),
        ((180.0, 50.0), (128, 255, 255), (0.2, 0.339)),
        ((300.1, 99.9), (255, 0, 255), (0.385, 0.155)),
        ((360.0, 100.0), (255, 0, 0), (0.701, 0.299)),
    ];
    for (given, rgb, xy) in cases {
        let (hue, saturation) = given;
        assert_eq!(hs_to_rgb(hue, saturation), rgb, "{given:?}");
        assert_eq!(hs_to_xy(hue, saturation), xy, "{given:?}");
    }
}

/// Also points no light can show.
#[test]
fn a_point_as_red_green_and_blue_as_hue_and_saturation_and_as_a_white() {
    let cases = [
        ((0.3, 0.3), (225, 228, 255), (234.0, 11.765), 7731),
        ((0.7, 0.29), (255, 0, 31), (352.706, 100.0), 6950),
        ((0.15, 0.06), (57, 53, 255), (241.188, 79.216), 1804),
        ((0.5, 0.4), (255, 183, 98), (32.484, 61.569), 2140),
        ((0.0, 0.0), (0, 63, 255), (225.176, 100.0), 2261),
        ((1.0, 0.0), (255, 0, 60), (345.882, 100.0), 97038),
        ((0.332, 0.5), (195, 255, 127), (88.125, 50.196), 5517),
    ];
    for (given, rgb, hs, kelvin) in cases {
        let (x, y) = given;
        assert_eq!(xy_to_rgb(x, y), rgb, "{given:?}");
        assert_eq!(xy_to_hs(x, y), hs, "{given:?}");
        assert_eq!(xy_to_kelvin(x, y), kelvin, "{given:?}");
    }
    // Python divides by zero there, and a light is as cold as it can be then.
    assert_eq!(xy_to_kelvin(0.332, 0.1858), u32::MAX);
    assert_eq!(xy_to_kelvin(0.5, 0.1858), u32::MAX);
}

#[test]
fn with_a_white_lamp_besides_the_coloured_ones() {
    let cases = [
        ((255, 0, 0), (255, 0, 0, 0)),
        ((0, 0, 255), (0, 0, 255, 0)),
        ((255, 255, 255), (0, 0, 0, 255)),
        ((0, 0, 0), (0, 0, 0, 0)),
        ((255, 136, 0), (255, 136, 0, 0)),
        ((18, 52, 86), (0, 43, 86, 23)),
        ((1, 2, 3), (0, 2, 3, 2)),
    ];
    for (given, expected) in cases {
        let (r, g, b) = given;
        assert_eq!(rgb_to_rgbw(r, g, b), expected, "{given:?}");
    }
    let cases = [
        ((255, 0, 0, 0), (255, 0, 0)),
        ((0, 0, 0, 255), (255, 255, 255)),
        ((200, 100, 0, 50), (200, 120, 40)),
        ((10, 20, 30, 255), (237, 246, 255)),
        ((0, 0, 0, 0), (0, 0, 0)),
    ];
    for (given, expected) in cases {
        let (r, g, b, w) = given;
        assert_eq!(rgbw_to_rgb(r, g, b, w), expected, "{given:?}");
    }
}

#[test]
fn with_a_cold_and_a_warm_white_lamp() {
    let cases = [
        ((255, 0, 0), (255, 0, 0, 0, 0), (255, 0, 0, 0, 0)),
        ((0, 0, 255), (0, 0, 255, 0, 0), (0, 0, 255, 0, 0)),
        (
            (255, 255, 255),
            (0, 76, 141, 255, 255),
            (0, 54, 97, 255, 255),
        ),
        ((0, 0, 0), (0, 0, 0, 0, 0), (0, 0, 0, 0, 0)),
        ((255, 136, 0), (255, 136, 0, 0, 0), (255, 136, 0, 0, 0)),
        ((18, 52, 86), (0, 43, 86, 20, 20), (0, 43, 86, 21, 21)),
        ((1, 2, 3), (0, 2, 3, 1, 1), (0, 2, 3, 1, 1)),
    ];
    for (given, usual, other) in cases {
        let (r, g, b) = given;
        assert_eq!(rgb_to_rgbww(r, g, b, USUAL), usual, "{given:?}");
        assert_eq!(rgb_to_rgbww(r, g, b, OTHER), other, "{given:?}");
    }
    let cases = [
        ((255, 0, 0, 0, 0), (255, 0, 0), (255, 0, 0)),
        ((0, 0, 0, 255, 0), (255, 255, 251), (255, 255, 251)),
        ((0, 0, 0, 0, 255), (255, 137, 14), (255, 167, 88)),
        ((200, 100, 0, 50, 80), (200, 109, 20), (200, 115, 31)),
        ((0, 0, 0, 0, 0), (0, 0, 0), (0, 0, 0)),
    ];
    for (given, usual, other) in cases {
        let (r, g, b, cold, warm) = given;
        assert_eq!(rgbww_to_rgb(r, g, b, cold, warm, USUAL), usual, "{given:?}");
        assert_eq!(rgbww_to_rgb(r, g, b, cold, warm, OTHER), other, "{given:?}");
    }
}

#[test]
fn a_white_as_a_colour_and_in_mired() {
    let cases = [
        (1, (15.981, 100.0), 1_000_000),
        (1000, (15.981, 100.0), 1000),
        (1900, (31.004, 100.0), 526),
        (2700, (28.395, 65.723), 370),
        (4000, (26.812, 34.87), 250),
        (6500, (49.231, 1.944), 153),
        (6600, (0.0, 0.0), 151),
        (6700, (294.406, 2.452), 149),
        (10000, (221.575, 20.9), 100),
        (50000, (220.341, 40.52), 20),
    ];
    for (kelvin, hs, mired) in cases {
        assert_eq!(kelvin_to_hs(kelvin), hs, "{kelvin}");
        assert_eq!(kelvin_to_mired(kelvin), mired, "{kelvin}");
    }
    let cases = [
        (153.0, 6535),
        (154.5, 6472),
        (250.0, 4000),
        (454.0, 2202),
        (500.0, 2000),
    ];
    for (mired, kelvin) in cases {
        assert_eq!(mired_to_kelvin(mired), kelvin, "{mired}");
    }
    // No temperature at all.
    assert_eq!(kelvin_to_mired(0), u32::MAX);
    assert_eq!(mired_to_kelvin(0.0), u32::MAX);
}

#[test]
fn a_white_with_a_cold_and_a_warm_lamp() {
    let cases = [
        ((2000, 255), (0, 0, 0, 0, 255)),
        ((2700, 255), (0, 0, 0, 96, 159)),
        ((2700, 100), (0, 0, 0, 37, 63)),
        ((4000, 128), (0, 0, 0, 92, 36)),
        ((6535, 7), (0, 0, 0, 7, 0)),
        ((3000, 0), (0, 0, 0, 0, 0)),
    ];
    for (given, expected) in cases {
        let (kelvin, brightness) = given;
        assert_eq!(
            kelvin_to_rgbww(kelvin, brightness, USUAL),
            expected,
            "{given:?}"
        );
    }
    // Warmer or colder than the light can: one lamp alone.
    assert_eq!(kelvin_to_rgbww(1500, 200, USUAL), (0, 0, 0, 0, 200));
    assert_eq!(kelvin_to_rgbww(9000, 200, USUAL), (0, 0, 0, 200, 0));
    // Only one white: it is the warm one.
    let one = Whites {
        warmest: 3000,
        coldest: 3000,
    };
    assert_eq!(kelvin_to_rgbww(3000, 200, one), (0, 0, 0, 0, 200));
}

#[test]
fn a_colour_has_a_name() {
    let cases = [
        ("red", (255, 0, 0)),
        ("DarkSeaGreen", (143, 188, 143)),
        ("dark sea green", (143, 188, 143)),
        ("aliceblue", (240, 248, 255)),
        ("yellowgreen", (154, 205, 50)),
        ("homeassistant", (24, 188, 242)),
        ("black", (0, 0, 0)),
    ];
    for (name, rgb) in cases {
        assert_eq!(named(name), Some(rgb), "{name}");
    }
    for name in ["", " ", "reddish", "#ff0000", "rot"] {
        assert_eq!(named(name), None, "{name}");
    }
}

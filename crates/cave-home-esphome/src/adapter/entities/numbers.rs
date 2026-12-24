// SPDX-License-Identifier: Apache-2.0
// Portions of aioesphomeapi (MIT): copyright 2018 Otto Winter
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Numbers as Home Assistant has them in its states and attributes, down to
//! the last digit: automations compare them as text.
//!
//! Ported from `fix_float_single_double_conversion` in `util.py` of
//! `aioesphomeapi` 44.24.1 (MIT) and `Entity._stringify_state` in
//! `helpers/entity.py` of Home Assistant 2026.5.2 (Apache-2.0).

use serde_json::{Value, json};

/// How many digits a state has at most.
const DIGITS: i32 = 15;

/// The number that a device meant. It has room for about seven digits, so its
/// 21.1 is 21.100000381469727 when it is read as it is.
pub fn meant(value: f32) -> f64 {
    let value = f64::from(value);
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    // Between -44 and 39 for the numbers there are.
    let before = value.abs().log10().ceil() as i32;
    round_to(value, 7 - before)
}

/// `value` with so many digits behind the point; with a negative number, so
/// many zeros before it. From the middle it goes to the even neighbour.
pub fn round_to(value: f64, digits: i32) -> f64 {
    let rounded = usize::try_from(digits).map_or_else(
        |_| {
            let unit = 10_f64.powi(-digits);
            Ok((value / unit).round_ties_even() * unit)
        },
        // The text is exact, so this is as good as it gets.
        |digits| format!("{value:.digits$}").parse(),
    );
    rounded.unwrap_or(value)
}

/// `value` without what is behind the point, as Python rounds it.
pub fn whole(value: f64) -> i32 {
    // The numbers a device sends here are small; a larger one becomes the
    // largest there is.
    value.round_ties_even() as i32
}

/// `value` as the text of a state: always with a point, and in powers of ten
/// where it would be long.
pub fn text(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }
    let digits = usize::try_from(DIGITS - 1).unwrap_or_default();
    let scientific = format!("{value:.digits$e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let exponent: i32 = exponent.parse().unwrap_or_default();
    if (-4..DIGITS - 1).contains(&exponent) {
        let behind = usize::try_from(DIGITS - 1 - exponent).unwrap_or_default();
        let fixed = format!("{value:.behind$}");
        let short = fixed.trim_end_matches('0');
        return if short.ends_with('.') {
            format!("{short}0")
        } else {
            short.to_owned()
        };
    }
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{mantissa}e{sign}{:02}", exponent.unsigned_abs())
}

/// `value` for an attribute, `null` for what is no number.
pub fn number(value: f32) -> Value {
    json!(finite(value))
}

/// The number a device meant, `None` for what it does not know.
pub fn finite(value: f32) -> Option<f64> {
    Some(meant(value)).filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::{finite, meant, round_to, text, whole};

    /// The texts are those that Python writes for these numbers with the code
    /// of `aioesphomeapi` 44.24.1 and `f"{value:.15}"`.
    #[test]
    fn a_number_is_written_as_the_device_meant_it() {
        for (sent, expected) in [
            (21.1, "21.1"),
            (-0.05, "-0.05"),
            (1013.25, "1013.25"),
            (99.95, "99.95"),
            (0.3, "0.3"),
            (2.5, "2.5"),
            (-7.0, "-7.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (100_000.0, "100000.0"),
            (1_234_567.0, "1234567.0"),
            (12_345_678.0, "12345680.0"),
            (9.99e13, "99900000000000.0"),
            (1e14, "1e+14"),
            (3.4e38, "3.4e+38"),
            (0.0001, "0.0001"),
            (0.000_123_45, "0.00012345"),
            (0.000_012_345, "1.2345e-05"),
            (1e-10, "1e-10"),
        ] {
            assert_eq!(text(meant(sent)), expected);
        }
    }

    /// The same for numbers with more digits than a device has.
    #[test]
    fn a_long_number_is_cut() {
        for (value, expected) in [
            (1.0 / 3.0, "0.333333333333333"),
            (123_456_789_012_345.0, "1.23456789012345e+14"),
            (99_999_999_999_999.9, "99999999999999.9"),
            (1.5e300, "1.5e+300"),
        ] {
            assert_eq!(text(value), expected);
        }
    }

    #[test]
    fn half_goes_to_the_even_neighbour() {
        assert_eq!([0.5, 1.5, 2.5, -0.5, 254.5].map(whole), [0, 2, 2, 0, 254]);
        assert_eq!(whole(f64::MAX), i32::MAX);
        assert_eq!(whole(f64::NAN), 0);
        let texts = [(0.125, 2), (19.04, 1), (1250.0, -2)]
            .map(|(value, digits)| text(round_to(value, digits)));
        assert_eq!(texts, ["0.12", "19.0", "1200.0"]);
    }

    #[test]
    fn what_is_no_number_is_not_known() {
        assert_eq!(
            [f32::NAN, f32::INFINITY, f32::NEG_INFINITY].map(finite),
            [None; 3]
        );
        assert_eq!(finite(1.0).map(text).as_deref(), Some("1.0"));
    }
}

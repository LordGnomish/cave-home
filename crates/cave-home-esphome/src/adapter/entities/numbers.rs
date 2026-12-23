// SPDX-License-Identifier: Apache-2.0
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

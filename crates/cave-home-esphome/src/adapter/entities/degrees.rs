// SPDX-License-Identifier: Apache-2.0
//! The degrees a device counts in (`TemperatureUnit` in `api.proto`). The home
//! counts in degrees Celsius (`util/unit_conversion.py`).

/// What stands behind a temperature in the home.
pub const HOME: &str = "°C";

const FAHRENHEIT: i32 = 1;
const KELVIN: i32 = 2;

/// `value` of a device that counts in `unit`, for the home. A unit that is not
/// known is taken for Celsius.
pub fn to_celsius(unit: i32, value: f64) -> f64 {
    match unit {
        FAHRENHEIT => (value - 32.0) / 1.8,
        KELVIN => value - 273.15,
        _ => value,
    }
}

/// `celsius` for a device that counts in `unit`, and takes only what is from
/// `least` to `most`. The home shows these two rounded, so what it lets through
/// can be a little outside.
pub fn from_celsius(unit: i32, celsius: f64, least: f64, most: f64) -> f64 {
    let value = match unit {
        FAHRENHEIT => celsius.mul_add(1.8, 32.0),
        KELVIN => celsius + 273.15,
        _ => celsius,
    };
    value.max(least).min(most)
}

#[cfg(test)]
mod tests {
    use super::{from_celsius, to_celsius};

    #[test]
    fn there_and_back() {
        for (unit, theirs, celsius) in [
            (0, 21.5, 21.5),
            (1, 70.7, 21.5),
            (1, -40.0, -40.0),
            (2, 294.65, 21.5),
            // Nobody knows what this one is.
            (3, 21.5, 21.5),
        ] {
            assert!((to_celsius(unit, theirs) - celsius).abs() < 1e-9, "{unit}");
            let back = from_celsius(unit, celsius, -100.0, 400.0);
            assert!((back - theirs).abs() < 1e-9, "{unit}");
        }
    }

    /// 86 °F are 30 °C, and 85 °F are shown as 29.4 °C and are 29.44.
    #[test]
    fn a_device_is_told_nothing_that_it_does_not_take() {
        for (celsius, expected) in [(29.5, 85.0), (4.0, 41.0)] {
            let told = from_celsius(1, celsius, 41.0, 85.0);
            assert!((told - expected).abs() < 1e-9, "{celsius}: {told}");
        }
    }
}

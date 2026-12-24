// SPDX-License-Identifier: Apache-2.0
//! The units of numbers: which ones go with what is measured, what is worth how
//! much of another, and how a home writes a number.

mod table;

use table::{FAMILIES, OTHERS, WITHOUT_UNITS};

/// Values whose units can be converted into one another.
#[derive(Debug)]
pub struct Family {
    /// What is measured in them (`device_class`).
    classes: &'static [&'static str],
    /// Each unit, how many of it are as much as one of the unit that has 1, and
    /// whether more of it is less: kilowatt hours for a hundred kilometres.
    units: &'static [(&'static str, f64, bool)],
}

const CELSIUS: &str = "°C";
const FAHRENHEIT: &str = "°F";
const KELVIN: &str = "K";
const TEMPERATURE: &str = "temperature";

/// What something can be measured in.
#[derive(Debug, Clone, Copy)]
pub enum Units {
    Temperature,
    Convertible(&'static Family),
    /// These, each for itself.
    Only(&'static [&'static str]),
}

impl Units {
    /// Those of the numbers of this `device_class`, `None` if any unit may do.
    #[must_use]
    pub fn of(device_class: &str) -> Option<Self> {
        if device_class == TEMPERATURE {
            return Some(Self::Temperature);
        }
        let mut families = FAMILIES.iter();
        if let Some(family) = families.find(|family| family.classes.contains(&device_class)) {
            return Some(Self::Convertible(family));
        }
        let other = OTHERS.iter().find(|(class, _)| *class == device_class);
        other.map(|(_, units)| Self::Only(units))
    }

    /// Whether `unit` is one of them. No unit is an empty text.
    #[must_use]
    pub fn has(self, unit: &str) -> bool {
        match self {
            Self::Temperature => [CELSIUS, FAHRENHEIT, KELVIN].contains(&unit),
            Self::Convertible(family) => family.units.iter().any(|(name, ..)| *name == unit),
            Self::Only(units) => units.contains(&unit),
        }
    }

    /// `value` in the unit `from`, in the unit `to`. `None` if that cannot be
    /// told.
    #[must_use]
    pub fn convert(self, value: f64, from: &str, to: &str) -> Option<f64> {
        if from == to {
            return Some(value);
        }
        match self {
            Self::Temperature => {
                let celsius = match from {
                    CELSIUS => value,
                    FAHRENHEIT => (value - 32.0) / 1.8,
                    KELVIN => value - 273.15,
                    _ => return None,
                };
                Some(match to {
                    CELSIUS => celsius,
                    FAHRENHEIT => {
                        // In two steps, as Home Assistant counts it.
                        let scaled = celsius * 1.8;
                        scaled + 32.0
                    }
                    KELVIN => celsius + 273.15,
                    _ => return None,
                })
            }
            Self::Convertible(family) => {
                let of = |unit: &str| family.units.iter().find(|(name, ..)| *name == unit);
                let (_, of_from, is_inverse) = of(from)?;
                let (_, of_to, to_inverse) = of(to)?;
                let value = value / of_from;
                Some(if is_inverse == to_inverse {
                    value * of_to
                } else {
                    of_to / value
                })
            }
            Self::Only(_) => None,
        }
    }
}

/// Whether Home Assistant knows sensors of this `device_class`.
#[must_use]
pub fn is_known(device_class: &str) -> bool {
    Units::of(device_class).is_some() || WITHOUT_UNITS.contains(&device_class)
}

/// The unit in which a home shows what is measured in `unit`, if that is another
/// one: it says every temperature in degrees Celsius.
#[must_use]
pub fn shown_in(device_class: Option<&str>, unit: &str) -> Option<&'static str> {
    (device_class == Some(TEMPERATURE) && unit == FAHRENHEIT).then_some(CELSIUS)
}

/// `number` as Home Assistant writes a state: with 15 digits at most
/// (`FLOAT_PRECISION`, `helpers/entity.py`), and one behind the point at least.
#[must_use]
pub fn written(number: f64) -> String {
    let text = format!("{number:.14e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    let power: i32 = power.parse().unwrap_or_default();
    let places = usize::try_from(14 - power).ok();
    let Some(places) = places.filter(|_| (-4..14).contains(&power)) else {
        let digits = digits.trim_end_matches('0').trim_end_matches('.');
        let sign = if power < 0 { '-' } else { '+' };
        return format!("{digits}e{sign}{:02}", power.abs());
    };
    let text = format!("{number:.places$}");
    let short = text.trim_end_matches('0');
    if short.ends_with('.') {
        format!("{short}0")
    } else {
        short.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_converted_within_their_kind() {
        for (class, value, from, to, expected) in [
            ("power", 1500.0, "W", "kW", Some(1.5)),
            ("energy", 2.0, "kWh", "Wh", Some(2000.0)),
            ("temperature", 77.0, "°F", "°C", Some(25.0)),
            ("temperature", 0.0, "°C", "K", Some(273.15)),
            ("energy_distance", 20.0, "kWh/100km", "km/kWh", Some(5.0)),
            ("wind_speed", 36.0, "km/h", "m/s", Some(10.0)),
            ("power", 1.0, "W", "h", None),
            ("humidity", 1.0, "%", "%", Some(1.0)),
            ("radon", 2.0, "pCi/L", "Bq/m³", Some(74.0)),
            ("energy", 10.0, "kWh", "thm", Some(0.341_295_634_070_405_5)),
        ] {
            let units = Units::of(class);
            let found = units.and_then(|units| units.convert(value, from, to));
            let is_near = match (found, expected) {
                (Some(found), Some(expected)) => (found - expected).abs() < 1e-9,
                (found, expected) => found == expected,
            };
            assert!(is_near, "{class}: {value} {from} is {found:?} {to}");
        }
        assert!(Units::of("monetary").is_none());
        let known = ["monetary", "temperature", "power", "humidity", "warmth"].map(is_known);
        assert_eq!(known, [true, true, true, true, false]);
    }

    /// What Python 3.14 writes with `f"{number:.15}"`.
    #[test]
    fn numbers_are_written_as_in_home_assistant() {
        for (number, expected) in [
            (20.0, "20.0"),
            (0.0, "0.0"),
            (-0.5, "-0.5"),
            (100.0, "100.0"),
            (0.1 + 0.2, "0.3"),
            (60.699_999_999_999_996, "60.7"),
            (0.0001, "0.0001"),
            (0.000_012_34, "1.234e-05"),
            (123_456_789_012_345.0, "1.23456789012345e+14"),
            (12_345_678_901_234.56, "12345678901234.6"),
            (1e14, "1e+14"),
            (1.5e15, "1.5e+15"),
            (1e20, "1e+20"),
        ] {
            assert_eq!(written(number), expected);
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The units of sensors, and what is worth how much of another.

mod table;

use table::{FAMILIES, OTHERS};

/// Values whose units can be converted into one another.
#[derive(Debug)]
pub struct Family {
    /// The kinds of sensors that have them (`device_class`).
    classes: &'static [&'static str],
    /// Each unit, how many of it are as much as one of the unit that has 1, and
    /// whether more of it is less: kilowatt hours for a hundred kilometres.
    units: &'static [(&'static str, f64, bool)],
}

const CELSIUS: &str = "°C";
const FAHRENHEIT: &str = "°F";
const KELVIN: &str = "K";
const TEMPERATURE: &str = "temperature";

/// What a kind of sensor can be measured in.
#[derive(Debug, Clone, Copy)]
pub enum Units {
    Temperature,
    Convertible(&'static Family),
    /// These, each for itself.
    Only(&'static [&'static str]),
}

impl Units {
    /// Those of the sensors of this `device_class`, `None` if any unit may do.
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

/// `value` in the unit `from`, in the unit `to`, for a sensor of this
/// `device_class`.
///
/// Without a class, or with one that has other units, it is up to the units: `None` if they are of two kinds, or if it depends on what is
/// measured. A gas in the air weighs what it weighs.
#[must_use]
pub fn converted(value: f64, device_class: Option<&str>, from: &str, to: &str) -> Option<f64> {
    let by = |units: Units| units.convert(value, from, to);
    if let Some(known) = device_class.and_then(Units::of).and_then(by) {
        return Some(known);
    }
    // Degrees are a temperature, and not the difference of two.
    if let Some(known) = by(Units::Temperature) {
        return Some(known);
    }
    let mut all = FAMILIES.iter().map(Units::Convertible).filter_map(by);
    let first = all.next()?;
    let is_same = |other: f64| (other - first).abs() <= first.abs() * 1e-9;
    all.all(is_same).then_some(first)
}

/// The unit in which a home shows a temperature that is measured in `unit`.
#[must_use]
pub fn shown_in(device_class: Option<&str>, unit: &str) -> Option<&'static str> {
    (device_class == Some(TEMPERATURE) && unit == FAHRENHEIT).then_some(CELSIUS)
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
    }

    #[test]
    fn a_unit_says_what_it_is_when_nobody_else_does() {
        for (class, from, to, expected) in [
            (Some("energy"), "Wh", "kWh", Some(0.002)),
            (None, "Wh", "kWh", Some(0.002)),
            (Some("something new"), "Wh", "kWh", Some(0.002)),
            (Some("humidity"), "Wh", "kWh", Some(0.002)),
            (None, "K", "°C", Some(-271.15)),
            (None, "Wh", "m³", None),
            (None, "Wh", "pieces", None),
            // That depends on the gas.
            (Some("carbon_monoxide"), "mg/m³", "ppm", Some(1.717_4)),
            (None, "μg/m³", "ppb", None),
        ] {
            let found = converted(2.0, class, from, to);
            let is_near = match (found, expected) {
                (Some(found), Some(expected)) => (found - expected).abs() < 1e-3,
                (found, expected) => found == expected,
            };
            assert!(is_near, "{class:?}: {from} is {found:?} {to}");
        }
    }
}

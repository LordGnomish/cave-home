// SPDX-License-Identifier: Apache-2.0
//! A number that is made of several: the warmest of three rooms, the power of
//! all sockets.

use super::{Member, Shown, UNAVAILABLE, attributes, average};
use crate::units::{Units, shown_in};
use cave_home_hub::{Attributes, State};
use serde_json::{Value, json};

/// What becomes of the numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calculation {
    Min,
    Max,
    Mean,
    Median,
    Last,
    First,
    Range,
    Deviation,
    Sum,
    Product,
}

impl Calculation {
    /// The words for them in a file.
    pub const ALL: [(&'static str, Self); 10] = [
        ("min", Self::Min),
        ("max", Self::Max),
        ("mean", Self::Mean),
        ("median", Self::Median),
        ("last", Self::Last),
        ("first_available", Self::First),
        ("range", Self::Range),
        ("stdev", Self::Deviation),
        ("sum", Self::Sum),
        ("product", Self::Product),
    ];

    /// The number that `values` make, and the attribute with the member that it
    /// comes from.
    fn of(self, values: &[(&State, f64)]) -> Option<(f64, Option<(&'static str, String)>)> {
        let numbers: Vec<f64> = values.iter().map(|(_, number)| *number).collect();
        let (first_member, first) = *values.first()?;
        let from = |name, better: fn(f64, f64) -> bool| {
            let mut best = (first_member, first);
            for (member, number) in values {
                if better(*number, best.1) {
                    best = (member, *number);
                }
            }
            (best.1, Some((name, best.0.entity_id.clone())))
        };
        let lowest = || from("min_entity_id", |one, best| one < best);
        let highest = || from("max_entity_id", |one, best| one > best);
        Some(match self {
            Self::Min => lowest(),
            Self::Max => highest(),
            Self::Mean => (average(&numbers), None),
            Self::Median => (median(numbers), None),
            Self::Last => {
                let mut last = (first_member, first);
                for (member, number) in values {
                    if member.last_updated > last.0.last_updated {
                        last = (member, *number);
                    }
                }
                let member = last.0.entity_id.clone();
                (last.1, Some(("last_entity_id", member)))
            }
            Self::First => {
                let member = first_member.entity_id.clone();
                (first, Some(("first_available_entity_id", member)))
            }
            Self::Range => (highest().0 - lowest().0, None),
            Self::Deviation => (deviation(&numbers)?, None),
            Self::Sum => (numbers.iter().sum::<f64>() + 0.0, None),
            Self::Product => (numbers.iter().product(), None),
        })
    }
}

/// How far `numbers` are from their mean, for a few of many (`stdev`). `None`
/// for fewer than two.
fn deviation(numbers: &[f64]) -> Option<f64> {
    let others = u32::try_from(numbers.len().checked_sub(1)?).ok()?;
    let mean = average(numbers);
    let squares = numbers.iter().map(|number| (number - mean).powi(2));
    (others > 0).then(|| (squares.sum::<f64>() / f64::from(others)).sqrt())
}

fn median(mut numbers: Vec<f64>) -> f64 {
    numbers.sort_by(f64::total_cmp);
    let half = numbers.len() / 2;
    if numbers.len() % 2 == 1 {
        numbers[half]
    } else {
        f64::midpoint(numbers[half - 1], numbers[half])
    }
}

/// How a sensor is calculated, and what is said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sensor {
    pub calculation: Calculation,
    /// Go on without those that say no number.
    pub without_others: bool,
    pub unit: Option<String>,
    pub device_class: Option<String>,
    pub state_class: Option<String>,
}

/// The number that `state` says.
fn number(state: &State) -> Option<f64> {
    let number: f64 = state.state.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

fn word<'s>(state: &'s State, name: &str) -> Option<&'s str> {
    let word = state.attributes.get(name).and_then(Value::as_str)?;
    (!word.is_empty()).then_some(word)
}

impl Sensor {
    /// What all of `members` say for `name`: the first word, and whether the
    /// others say the same. `None` if one of them says nothing.
    fn of_all<'s>(members: &[&'s State], name: &str) -> Option<(&'s str, Vec<&'s str>)> {
        let words: Option<Vec<&str>> = members.iter().map(|one| word(one, name)).collect();
        let words = words?;
        Some((words.first()?, words))
    }

    fn same(members: &[&State], name: &str) -> Option<String> {
        let (first, all) = Self::of_all(members, name)?;
        let is_same = all.iter().all(|word| *word == first);
        is_same.then(|| first.to_owned())
    }

    /// The unit of the group: that of the first one, if those of the others can
    /// be converted into it.
    fn unit(&self, members: &[&State], class: Option<&str>) -> Option<String> {
        if self.unit.is_some() {
            return self.unit.clone();
        }
        let (first, all) = Self::of_all(members, "unit_of_measurement")?;
        let fits = match class {
            Some(class) => {
                let units = Units::of(class)?;
                all.iter().all(|unit| units.has(unit))
            }
            None => all.iter().all(|unit| *unit == first),
        };
        fits.then(|| first.to_owned())
    }
}

/// The units that the members of a sensor may have.
#[derive(Debug, Clone)]
pub enum Allowed {
    /// All that go with its kind.
    Any(Units),
    /// This one.
    Only(String),
}

pub fn sensor(sensor: &Sensor, members: &[Member], allowed: &mut Option<Allowed>) -> Shown {
    let there = members.iter().filter_map(|(_, state)| state.as_ref());
    let numbers = there.clone().filter(|state| number(state).is_some());
    let numbers: Vec<&State> = numbers.collect();
    // What it is made of is known only if all of them are, unless it goes on
    // without some.
    let is_whole = !numbers.is_empty() && (sensor.without_others || numbers.len() == members.len());
    let known: &[&State] = if is_whole { &numbers } else { &[] };
    let same = |given: &Option<String>, name| {
        let given = given.clone();
        given.or_else(|| Sensor::same(known, name))
    };
    let state_class = same(&sensor.state_class, "state_class");
    let class = same(&sensor.device_class, "device_class");
    let unit = sensor.unit(known, class.as_deref());

    // As soon as there is a unit, whoever has none that goes with it is left out,
    // also when the unit of the group cannot be told any more.
    let units = class.as_deref().and_then(Units::of);
    if sensor.without_others || allowed.is_none() {
        *allowed = unit.as_ref().and_then(|unit| match (units, &class) {
            (Some(units), _) => Some(Allowed::Any(units)),
            (None, None) => Some(Allowed::Only(unit.clone())),
            (None, Some(_)) => None,
        });
    }
    let value = |state: &State| -> Option<f64> {
        let number = number(state)?;
        let from = word(state, "unit_of_measurement").unwrap_or_default();
        match &*allowed {
            None => Some(number),
            Some(Allowed::Only(unit)) => (from == unit.as_str()).then_some(number),
            Some(Allowed::Any(Units::Only(units))) => units.contains(&from).then_some(number),
            Some(Allowed::Any(units)) => units.convert(number, from, unit.as_deref()?),
        }
    };
    let values: Vec<(&State, f64)> = numbers
        .iter()
        .filter_map(|state| Some((*state, value(state)?)))
        .collect();
    let is_enough = !values.is_empty() && (sensor.without_others || values.len() == members.len());
    let found = is_enough.then(|| sensor.calculation.of(&values)).flatten();
    let (value, from) = found.unzip();

    let shown_unit = unit.as_deref().and_then(|unit| {
        let to = shown_in(class.as_deref(), unit)?;
        Some((unit, to))
    });
    let value = value.map(|value| {
        let shown = shown_unit.zip(units);
        shown
            .and_then(|((from, to), units)| units.convert(value, from, to))
            .unwrap_or(value)
    });
    let unit = shown_unit.map(|(_, to)| to.to_owned()).or(unit);
    let mut said: Attributes = attributes([
        ("icon", class.is_none().then(|| json!("mdi:calculator"))),
        ("device_class", class.map(Value::from)),
        ("state_class", state_class.map(Value::from)),
        ("unit_of_measurement", unit.map(Value::from)),
    ]);
    if let Some((name, member)) = from.flatten() {
        said.insert(name.to_owned(), json!(member));
    }
    Shown {
        is_available: there.clone().any(|one| one.state != UNAVAILABLE),
        state: value.filter(|value| value.is_finite()).map(shown),
        attributes: said,
    }
}

/// `number` as Home Assistant writes a state: with 15 digits at most
/// (`FLOAT_PRECISION`, `helpers/entity.py`), and one behind the point at least.
fn shown(number: f64) -> String {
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

    /// What Python 3.14 writes with `f"{number:.15}"`.
    #[test]
    fn numbers_are_written_as_in_home_assistant() {
        for (number, expected) in [
            (20.0, "20.0"),
            (0.0, "0.0"),
            (-0.5, "-0.5"),
            (100.0, "100.0"),
            (60.699_999_999_999_996, "60.7"),
            (0.0001, "0.0001"),
            (0.000_012_34, "1.234e-05"),
            (123_456_789_012_345.0, "1.23456789012345e+14"),
            (12_345_678_901_234.56, "12345678901234.6"),
            (1e14, "1e+14"),
            (1.5e15, "1.5e+15"),
            (1e20, "1e+20"),
        ] {
            assert_eq!(shown(number), expected);
        }
    }

    #[test]
    fn a_deviation_needs_two_numbers() {
        assert_eq!(deviation(&[]), None);
        assert_eq!(deviation(&[3.0]), None);
        assert_eq!(deviation(&[3.0, 3.0]), Some(0.0));
    }
}

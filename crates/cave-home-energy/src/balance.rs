// SPDX-License-Identifier: Apache-2.0
//! The balance of a house at one moment, or over one day.
//!
//! Whatever comes into the house goes somewhere: what the grid, the roof and
//! the battery give is what the car and everything else take. Everything else
//! has no meter of its own, so it is worked out from the others, and only if
//! all of them are known.
//!
//! Nothing is counted twice:
//!
//! - What a car takes is part of what the house takes. It is taken off the
//!   rest.
//! - A battery behind the inverter of the roof is part of what that inverter
//!   gives. It is taken off the roof, and not added to the house again.
//! - A battery is no source of sun: what it gives to the grid is not to spare.

/// How far a sum may be below 0 and count as 0: the meters of a house are not
/// read in the same second.
const SKEW: f64 = 100.0;
/// The same for a day, in kWh.
pub(crate) const DAY_SKEW: f64 = 0.1;
/// The part of what a battery gives that can get lost in the inverter it is
/// behind.
const LOST: f64 = 0.1;

/// What one part of the house says, in W or in kWh.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// What to call it when it is missing.
    pub name: String,
    pub value: Option<f64>,
}

/// A battery of the house. Positive is what it gives.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryReading {
    pub gives: Reading,
    /// Whether it is behind the inverter of a roof, so that what that inverter
    /// says has the battery in it.
    pub is_behind_roof: bool,
}

/// What all parts of a house say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct House {
    /// Positive is what comes from the grid. `None` if the house has no meter
    /// there.
    pub grid: Option<Reading>,
    pub roofs: Vec<Reading>,
    pub batteries: Vec<BatteryReading>,
    pub cars: Vec<Reading>,
}

/// Whether something can be said.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Known(f64),
    /// These parts say nothing at the moment.
    Missing(Vec<String>),
    /// The house would take less than nothing, so a part of it is not known at
    /// all, or a meter counts the other way around.
    DoesNotAddUp,
}

/// Whether the house is looked at for a moment or for a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Now,
    Day,
}

impl Span {
    const fn skew(self) -> f64 {
        match self {
            Self::Now => SKEW,
            Self::Day => DAY_SKEW,
        }
    }

    /// `answer`, which may be `lost` below 0, and what the meters are apart.
    fn at_least_nothing(self, answer: Answer, lost: f64) -> Answer {
        match answer {
            Answer::Known(value) if value < -self.skew() - lost => Answer::DoesNotAddUp,
            Answer::Known(value) => Answer::Known(value.max(0.0)),
            answer => answer,
        }
    }
}

/// The sum of `parts`, each times its factor.
fn sum<'a>(parts: impl IntoIterator<Item = (&'a Reading, f64)>) -> Answer {
    let (mut sum, mut missing) = (0.0, Vec::new());
    for (part, factor) in parts {
        match part.value {
            Some(value) => sum = value.mul_add(factor, sum),
            None if !missing.contains(&part.name) => missing.push(part.name.clone()),
            None => {}
        }
    }
    if missing.is_empty() {
        Answer::Known(sum)
    } else {
        Answer::Missing(missing)
    }
}

impl House {
    fn behind_roof(&self, is_behind: bool) -> impl Iterator<Item = &Reading> {
        let batteries = self.batteries.iter();
        batteries
            .filter(move |battery| battery.is_behind_roof == is_behind)
            .map(|battery| &battery.gives)
    }

    /// What the panels give.
    #[must_use]
    pub fn sun(&self, span: Span) -> Answer {
        let roofs = self.roofs.iter().map(|roof| (roof, 1.0));
        let behind = self.behind_roof(true).map(|battery| (battery, -1.0));
        let given = self.behind_roof(true).filter_map(|battery| battery.value);
        let lost = LOST * given.sum::<f64>().max(0.0);
        span.at_least_nothing(sum(roofs.chain(behind)), lost)
    }

    /// What all batteries give. Below 0 they are charged.
    #[must_use]
    pub fn battery(&self) -> Answer {
        sum(self.batteries.iter().map(|battery| (&battery.gives, 1.0)))
    }

    /// What all cars take.
    #[must_use]
    pub fn cars(&self) -> Answer {
        sum(self.cars.iter().map(|car| (car, 1.0)))
    }

    /// What everything else in the house takes. `None` without a meter for the
    /// grid.
    #[must_use]
    pub fn rest(&self, span: Span) -> Option<Answer> {
        let grid = self.grid.iter().map(|grid| (grid, 1.0));
        let roofs = self.roofs.iter().map(|roof| (roof, 1.0));
        let batteries = self.behind_roof(false).map(|battery| (battery, 1.0));
        let cars = self.cars.iter().map(|car| (car, -1.0));
        self.grid.as_ref()?;
        let rest = sum(grid.chain(roofs).chain(batteries).chain(cars));
        Some(span.at_least_nothing(rest, 0.0))
    }

    /// How much sun nobody in the house wants at the moment: what goes to the
    /// grid and does not come out of a battery. `None` without a meter for the
    /// grid.
    #[must_use]
    pub fn to_spare(&self) -> Option<Answer> {
        let grid = self.grid.as_ref()?;
        let batteries = self.batteries.iter().map(|battery| (&battery.gives, 0.0));
        let answer = sum(batteries.chain([(grid, -1.0)]));
        let Answer::Known(to_grid) = answer else {
            return Some(answer);
        };
        let from_batteries: f64 = self
            .batteries
            .iter()
            .filter_map(|battery| battery.gives.value)
            .sum();
        Some(Answer::Known((to_grid - from_batteries.max(0.0)).max(0.0)))
    }
}

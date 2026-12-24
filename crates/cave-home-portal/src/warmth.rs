// SPDX-License-Identifier: Apache-2.0
//! How warm it is to be: the temperatures that a thermostat takes.
//!
//! Which ones it has is for the device to say, by the rules of Home Assistant
//! (frontend 20260429.4,
//! `src/state-control/climate/ha-state-control-climate-temperature.ts`). A finger
//! goes by the steps of the device, and a button by half a degree: a tenth is
//! too little for one press.
//!
//! A temperature is a whole number of hundredths of a degree here, so that a
//! step more than 21.6 is 21.8 and not 21.800000000000004.

use crate::control;
use crate::viewmodel::{EntityState, rounded};
use std::fmt;

/// A temperature in hundredths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Degrees(i32);

/// What a thermostat goes from and to if it does not say
/// (`homeassistant/components/climate/const.py`, release 2026.5.2).
const USUAL_LIMITS: [Degrees; 2] = [Degrees(700), Degrees(3500)];

/// What a button goes by, and a device that says nothing about its steps.
const HALF: Degrees = Degrees(50);

impl Degrees {
    /// The hundredth next to `celsius`, `None` if it is no number.
    pub(crate) fn new(celsius: f64) -> Option<Self> {
        // Written and read, because a cast would say nothing about what is
        // beyond.
        format!("{:.0}", celsius * 100.0).parse().ok().map(Self)
    }

    /// The temperature in a form, written the way the page writes it.
    fn read(text: &str) -> Option<Self> {
        let degrees = Self::new(text.parse().ok()?)?;
        (degrees.to_string() == text).then_some(degrees)
    }

    /// The number with one decimal at most. A thermometer has no more to say.
    pub(crate) fn tenths(self) -> String {
        rounded(self.celsius(), 1)
    }

    #[must_use]
    pub fn celsius(self) -> f64 {
        f64::from(self.0) / 100.0
    }
}

/// With a point, as a program writes it.
impl fmt::Display for Degrees {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&rounded(self.celsius(), 2))
    }
}

/// One temperature that somebody can set: where it is, and where it can go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dial {
    pub now: Degrees,
    pub least: Degrees,
    pub most: Degrees,
    /// Between two places of the slider.
    pub step: Degrees,
}

impl Dial {
    /// What a button goes by: half a degree, or the next that the device can do.
    #[must_use]
    pub fn by(self) -> Degrees {
        let steps = HALF.0.div_euclid(self.step.0) + i32::from(HALF.0 % self.step.0 != 0);
        Degrees(self.step.0 * steps)
    }

    /// Where the two buttons take it: colder and warmer, and no further than it
    /// can go.
    #[must_use]
    pub fn next(self) -> [Degrees; 2] {
        let (now, by) = (self.now.0, self.by().0);
        let colder = Degrees((now - 1).div_euclid(by) * by);
        let warmer = Degrees((now.div_euclid(by) + 1) * by);
        // Somebody may have set it at the device, beyond these limits.
        let [colder, warmer] = [colder, warmer].map(|to| to.clamp(self.least, self.most));
        [colder.min(self.now), warmer.max(self.now)]
    }

    /// The temperature that `value` from a form says, `None` if it cannot go
    /// there.
    fn read(self, value: &str) -> Option<Degrees> {
        let wanted = Degrees::read(value)?;
        (self.least..=self.most).contains(&wanted).then_some(wanted)
    }
}

/// How warm it is to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    /// So warm.
    One(Dial),
    /// Not colder than the first one, and not warmer than the second one.
    Between([Dial; 2]),
}

/// What a thermostat says about the temperature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Warmth {
    /// How warm it is, `None` for one without a thermometer.
    pub is: Option<Degrees>,
    pub wanted: Wanted,
}

/// A temperature that somebody wants, or two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warm {
    To(Degrees),
    Between(Degrees, Degrees),
}

/// The words for the three temperatures in a form.
pub(crate) const ONE: &str = "temperature";
pub(crate) const LOW: &str = "low";
pub(crate) const HIGH: &str = "high";

/// `ClimateEntityFeature.TARGET_TEMPERATURE` and `TARGET_TEMPERATURE_RANGE`.
const HAS_ONE: u32 = 1;
const HAS_TWO: u32 = 2;

impl Warmth {
    /// What the page of a thermostat in this `state` has, `None` for one that
    /// takes no temperature, or does not say which one it has.
    pub(crate) fn of(state: &EntityState) -> Option<Self> {
        let degrees = |name: &str| state.number(name).and_then(Degrees::new);
        let features = control::features(state).unwrap_or(0);
        let step = degrees("target_temp_step").filter(|step| step.0 > 0);
        let step = step.unwrap_or(HALF);
        let limits = [degrees("min_temp"), degrees("max_temp")];
        let [least, most] = [0, 1].map(|end| limits[end].unwrap_or(USUAL_LIMITS[end]));
        let dial = |now, least: Degrees, most: Degrees| {
            // The first step between them, and the last one.
            let begin = -(-least.0).div_euclid(step.0) * step.0;
            let end = most.0.div_euclid(step.0) * step.0;
            Dial {
                now,
                least: Degrees(begin),
                most: Degrees(end.max(begin)),
                step,
            }
        };
        let one = degrees("temperature").filter(|_| features & HAS_ONE != 0);
        let two = degrees("target_temp_low").zip(degrees("target_temp_high"));
        let two = two.filter(|_| features & HAS_TWO != 0);
        let wanted = match (one, two) {
            (Some(now), _) => Wanted::One(dial(now, least, most)),
            (None, Some((low, high))) => {
                Wanted::Between([dial(low, least, high), dial(high, low, most)])
            }
            (None, None) => return None,
        };
        let is = degrees("current_temperature");
        Some(Self { is, wanted })
    }

    /// What a form with this `word` and `value` wants. `other` is where the
    /// second one of two temperatures is by the page: the device may not have
    /// said yet what somebody has set a moment ago.
    pub(crate) fn read(self, word: &str, value: &str, other: &str) -> Option<Warm> {
        match (self.wanted, word) {
            (Wanted::One(dial), ONE) => dial.read(value).map(Warm::To),
            (Wanted::Between([low, high]), LOW) => {
                let least = low.read(value)?;
                let other = Dial { least, ..high }.read(other);
                Some(Warm::Between(least, other.unwrap_or(high.now)))
            }
            (Wanted::Between([low, high]), HIGH) => {
                let most = high.read(value)?;
                let other = Dial { most, ..low }.read(other);
                Some(Warm::Between(other.unwrap_or(low.now), most))
            }
            _ => None,
        }
    }
}

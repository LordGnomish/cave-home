// SPDX-License-Identifier: Apache-2.0
//! What a heat pump tells about itself and what it can be told, whichever way
//! it is reached.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One thing a heat pump tells, or can be told. In settings it is written in
/// small letters with `_`: `hot_water_target`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    // Of a heating circuit.
    /// What the household calls the circuit.
    CircuitName,
    RoomTemperature,
    CircuitSupplyTemperature,
    /// How warm it is to be now, for a device that says and takes only that.
    WantedTemperature,
    /// How the circuit runs: a word of Home Assistant (`off`, `heat`, `cool`,
    /// `heat_cool`, `auto`) or of the maker (`standby`, `heating`).
    Mode,
    /// The programme that counts now: `comfort`, `normal`, `reduced`, `eco`.
    Program,
    ComfortTemperature,
    EcoTemperature,
    NormalTemperature,
    ReducedTemperature,
    CurveSlope,
    CurveShift,
    CircuitPump,
    // Of the hot water.
    HotWaterTemperature,
    HotWaterTarget,
    /// Whether hot water is made at all, at its times.
    HotWaterOn,
    HotWaterCharging,
    /// Hot water once, now and outside its times.
    HotWaterOnce,
    // Of the whole device.
    OutsideTemperature,
    SupplyTemperature,
    ReturnTemperature,
    /// What the refrigerant circuit does: `off`, `heating`, `cooling`,
    /// `defrosting`.
    Activity,
    Defrosting,
    /// In watts, like the next one.
    PowerTaken,
    HeatGiven,
    // In kilowatt-hours.
    ElectricityHeatingToday,
    ElectricityHotWaterToday,
    ElectricityHeatingYear,
    ElectricityHotWaterYear,
    HeatHeatingToday,
    HeatHotWaterToday,
    HeatHeatingYear,
    HeatHotWaterYear,
    /// The coefficient of performance as the device says it.
    Cop,
    /// Heat given for each kilowatt-hour taken, today.
    CopToday,
    /// The same for this year.
    CopYear,
    /// How many faults there are.
    Faults,
    /// Which ones.
    FaultCodes,
    /// Whether it is to be quieter at the times that are set for that.
    Quiet,
    /// How much quieter it is now: `off`, `slightly`, `most`.
    QuietLevel,
    /// What the supply of electricity wishes, as SG Ready has it: `blocked`,
    /// `normal`, `recommended`, `forced`.
    SmartGrid,
    // Of a compressor.
    Compressor,
    CompressorStarts,
    CompressorHours,
    CompressorSpeed,
}

/// The three forms a value has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Number,
    Yes,
    Text,
}

impl What {
    pub(super) const fn form(self) -> Form {
        match self {
            Self::CircuitName
            | Self::Mode
            | Self::Program
            | Self::Activity
            | Self::FaultCodes
            | Self::QuietLevel
            | Self::SmartGrid => Form::Text,
            Self::CircuitPump
            | Self::HotWaterOn
            | Self::HotWaterCharging
            | Self::HotWaterOnce
            | Self::Defrosting
            | Self::Quiet
            | Self::Compressor => Form::Yes,
            _ => Form::Number,
        }
    }

    pub(super) const fn is_temperature(self) -> bool {
        matches!(
            self,
            Self::RoomTemperature
                | Self::CircuitSupplyTemperature
                | Self::WantedTemperature
                | Self::ComfortTemperature
                | Self::EcoTemperature
                | Self::NormalTemperature
                | Self::ReducedTemperature
                | Self::HotWaterTemperature
                | Self::HotWaterTarget
                | Self::OutsideTemperature
                | Self::SupplyTemperature
                | Self::ReturnTemperature
        )
    }

    /// Whether it belongs to one of several heating circuits.
    pub(super) const fn is_of_a_circuit(self) -> bool {
        matches!(
            self,
            Self::CircuitName
                | Self::RoomTemperature
                | Self::CircuitSupplyTemperature
                | Self::WantedTemperature
                | Self::Mode
                | Self::Program
                | Self::ComfortTemperature
                | Self::EcoTemperature
                | Self::NormalTemperature
                | Self::ReducedTemperature
                | Self::CurveSlope
                | Self::CurveShift
                | Self::CircuitPump
        )
    }

    pub(super) const fn is_of_a_compressor(self) -> bool {
        matches!(
            self,
            Self::Compressor
                | Self::CompressorStarts
                | Self::CompressorHours
                | Self::CompressorSpeed
        )
    }
}

/// What it is, and of which circuit or compressor. The first one is 0, and
/// everything else is of part 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Point {
    pub what: What,
    pub part: u8,
}

impl What {
    pub(super) const fn of(self, part: u8) -> Point {
        Point { what: self, part }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Yes(bool),
    Number(f64),
    Text(String),
}

impl Value {
    pub const fn number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            _ => None,
        }
    }

    pub const fn yes(&self) -> Option<bool> {
        match self {
            Self::Yes(yes) => Some(*yes),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Whether a device that says `self` has done `other`. Numbers have gone
    /// through the rounding of the device.
    pub fn is_as_good_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => (a - b).abs() < 0.051,
            _ => self == other,
        }
    }
}

/// A number as a person writes it: 21.1 and not 21.100000381.
pub fn plain(number: f64) -> String {
    let rounded = (number * 1000.0).round() / 1000.0;
    // No `-0`.
    format!("{}", rounded + 0.0)
}

/// What a device takes for a point.
#[derive(Debug, Clone, PartialEq)]
pub enum Takes {
    Number(Limits),
    /// One of these.
    Words(Vec<String>),
    /// Yes or no.
    Yes,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl Limits {
    /// The highest value the device takes that is not above `wanted`.
    pub fn not_above(&self, wanted: f64) -> f64 {
        let wanted = wanted.min(self.max);
        if self.step > 0.0 && wanted > self.min {
            // A little more, because 0.1 is no number a computer has.
            let steps = ((wanted - self.min) / self.step + 1e-6).floor();
            steps.mul_add(self.step, self.min)
        } else {
            wanted.max(self.min)
        }
    }

    /// The value nearest to `wanted` that the device takes.
    pub fn nearest(&self, wanted: f64) -> f64 {
        self.not_above(wanted + self.step.max(0.0) / 2.0)
    }
}

/// What is known of a point. Without a value the device has the point and says
/// nothing that makes sense about it, a sensor that is not connected say.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub value: Option<Value>,
    pub takes: Option<Takes>,
}

impl Reading {
    pub const fn of(value: Option<Value>) -> Self {
        Self { value, takes: None }
    }
}

pub type Readings = BTreeMap<Point, Reading>;

/// The value of `point`.
pub fn value(readings: &Readings, point: Point) -> Option<&Value> {
    readings.get(&point)?.value.as_ref()
}

pub fn number(readings: &Readings, point: Point) -> Option<f64> {
    value(readings, point)?.number()
}

pub fn text(readings: &Readings, point: Point) -> Option<&str> {
    value(readings, point)?.text()
}

pub fn yes(readings: &Readings, point: Point) -> Option<bool> {
    value(readings, point)?.yes()
}

/// Add what follows from the rest: how much heat the device has made out of a
/// kilowatt-hour, where it does not say that itself.
pub fn complete(readings: &mut Readings) {
    let sums = [
        (
            What::CopToday,
            [What::HeatHeatingToday, What::HeatHotWaterToday],
            [
                What::ElectricityHeatingToday,
                What::ElectricityHotWaterToday,
            ],
        ),
        (
            What::CopYear,
            [What::HeatHeatingYear, What::HeatHotWaterYear],
            [What::ElectricityHeatingYear, What::ElectricityHotWaterYear],
        ),
    ];
    for (ratio, heat, electricity) in sums {
        if readings.contains_key(&ratio.of(0)) {
            continue;
        }
        // One that is not there is of a device that only heats, or only makes
        // hot water. The two sums have to be about the same, though.
        let pairs: Vec<_> = heat
            .into_iter()
            .zip(electricity)
            .filter(|(heat, electricity)| {
                readings.contains_key(&heat.of(0)) || readings.contains_key(&electricity.of(0))
            })
            .map(|(heat, electricity)| {
                let of = |what: What| number(readings, what.of(0));
                Some((of(heat)?, of(electricity)?))
            })
            .collect();
        if pairs.is_empty() {
            continue;
        }
        let known: Option<Vec<(f64, f64)>> = pairs.into_iter().collect();
        let value = known.and_then(|pairs| {
            let heat: f64 = pairs.iter().map(|pair| pair.0).sum();
            let electricity: f64 = pairs.iter().map(|pair| pair.1).sum();
            (electricity > 0.0).then(|| (heat / electricity * 100.0).round() / 100.0)
        });
        readings.insert(ratio.of(0), Reading::of(value.map(Value::Number)));
    }
}

#[cfg(test)]
mod tests {
    use super::{Limits, Reading, Readings, Value, What, complete, number, plain};

    #[test]
    fn a_wish_is_rounded_down_to_what_the_device_takes() {
        let whole = Limits {
            min: 10.0,
            max: 60.0,
            step: 1.0,
        };
        assert!((whole.not_above(52.5) - 52.0).abs() < 1e-9);
        assert!((whole.not_above(70.0) - 60.0).abs() < 1e-9);
        assert!((whole.not_above(3.0) - 10.0).abs() < 1e-9);
        let tenths = Limits {
            min: 3.0,
            max: 37.0,
            step: 0.1,
        };
        assert!((tenths.not_above(21.3) - 21.3).abs() < 1e-9);
    }

    #[test]
    fn what_a_person_wants_is_rounded_to_the_nearest() {
        let half = Limits {
            min: 3.0,
            max: 37.0,
            step: 0.5,
        };
        assert!((half.nearest(21.3) - 21.5).abs() < 1e-9);
        assert!((half.nearest(21.2) - 21.0).abs() < 1e-9);
        assert!((half.nearest(37.0) - 37.0).abs() < 1e-9);
    }

    #[test]
    fn numbers_are_written_as_people_write_them() {
        assert_eq!(plain(21.100_000_381), "21.1");
        assert_eq!(plain(-0.000_01), "0");
        assert_eq!(plain(45.0), "45");
    }

    fn with(values: &[(What, Option<f64>)]) -> Readings {
        let readings = values
            .iter()
            .map(|(what, value)| (what.of(0), Reading::of(value.map(Value::Number))));
        let mut readings = readings.collect();
        complete(&mut readings);
        readings
    }

    #[test]
    fn the_heat_for_each_kilowatt_hour_is_worked_out_of_both_sums() {
        let all = [
            (What::HeatHeatingToday, Some(20.0)),
            (What::HeatHotWaterToday, Some(6.0)),
            (What::ElectricityHeatingToday, Some(5.0)),
            (What::ElectricityHotWaterToday, Some(3.0)),
        ];
        assert_eq!(number(&with(&all), What::CopToday.of(0)), Some(3.25));
        // Heat for the hot water without its electricity would be too much.
        assert_eq!(number(&with(&all[..3]), What::CopToday.of(0)), None);
        let heating_only = [all[0], all[2]];
        assert_eq!(
            number(&with(&heating_only), What::CopToday.of(0)),
            Some(4.0)
        );
        let summer = [
            (What::HeatHeatingToday, Some(0.0)),
            (What::ElectricityHeatingToday, Some(0.0)),
        ];
        let summer = with(&summer);
        assert!(summer.contains_key(&What::CopToday.of(0)));
        assert_eq!(number(&summer, What::CopToday.of(0)), None);
    }
}

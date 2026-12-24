// SPDX-License-Identifier: Apache-2.0
//! What a sensor on the bus can measure.
//!
//! A telegram says nothing about the kind of its value: a person writes it
//! into `knx.yaml`, by the name (`temperature`) or the number (`9.001`) of its
//! datapoint type. A [`ValueType`] reads the value, and knows its unit and what
//! Home Assistant calls that kind of measurement.

mod table;

use crate::dpt::{
    dpt4, dpt5, dpt6, dpt7, dpt8, dpt9, dpt12, dpt13, dpt14, dpt16, dpt17, dpt29, dpt234,
};
use crate::error::{KnxError, Result};
use crate::telegram::Payload;
use core::fmt;

/// A datapoint type with a number or a text in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ValueType {
    /// The first part of its number: how the value is written.
    pub main: u16,
    /// The second part: what it means. `None` if only the first is known.
    pub sub: Option<u16>,
    /// Its name in `knx.yaml`.
    pub name: &'static str,
    pub unit: Option<&'static str>,
    /// `device_class` of the sensor in Home Assistant.
    pub device_class: Option<&'static str>,
    /// `state_class` of the sensor in Home Assistant.
    pub state_class: Option<&'static str>,
    /// The smallest and the largest value there can be.
    limits: Option<(f64, f64)>,
}

/// What a telegram says, read as a [`ValueType`].
#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    Whole(i64),
    Decimal(f64),
    Text(String),
}

/// As Home Assistant writes it: a decimal number has fifteen digits at most, and its
/// point or, if it is far from 1, a power of ten.
impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Whole(number) => number.fmt(f),
            Self::Decimal(number) => {
                let written = format!("{number:.14e}");
                let (digits, power) = written.split_once('e').unwrap_or((&written, "0"));
                match power.parse::<i32>() {
                    Ok(power) if !(-4..14).contains(&power) => {
                        let digits = digits.trim_end_matches('0').trim_end_matches('.');
                        write!(f, "{digits}e{power:+03}")
                    }
                    _ => write!(f, "{:?}", written.parse().unwrap_or(*number)),
                }
            }
            Self::Text(text) => text.fmt(f),
        }
    }
}

impl ValueType {
    const fn new(main: u16, sub: Option<u16>, name: &'static str) -> Self {
        Self {
            main,
            sub,
            name,
            unit: None,
            device_class: None,
            state_class: Some("measurement"),
            limits: None,
        }
    }

    const fn unit(mut self, unit: &'static str) -> Self {
        self.unit = Some(unit);
        self
    }

    const fn device_class(mut self, class: &'static str) -> Self {
        self.device_class = Some(class);
        self
    }

    const fn state_class(mut self, class: &'static str) -> Self {
        self.state_class = Some(class);
        self
    }

    const fn no_state_class(mut self) -> Self {
        self.state_class = None;
        self
    }

    const fn within(mut self, least: f64, most: f64) -> Self {
        self.limits = Some((least, most));
        self
    }

    /// The type that `word` names: by its name, or by its number, `9.001`,
    /// `9` or `DPT-9`. In front of a number only that word is passed over.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        let word = word.trim();
        let by_name = table::ALL.iter().find(|kind| kind.name == word);
        if let Some(kind) = by_name {
            return Some(*kind);
        }
        let upper = word.to_ascii_uppercase();
        let number = upper.strip_prefix("DPT").unwrap_or(&upper);
        let number = number.trim_start_matches('-').trim();
        let part = |digits: &str| digits.trim().parse().ok();
        let (main, sub) = match number.split_once('.') {
            Some((main, sub)) => (part(main)?, Some(part(sub)?)),
            // Of the texts, the one without a second part is the plain one.
            None => match part(number)? {
                16 => (16, Some(0)),
                main => (main, None),
            },
        };
        let mut all = table::ALL.iter();
        all.find(|kind| kind.main == main && kind.sub == sub)
            .copied()
    }

    /// The names of all types, for whoever has mistyped one.
    pub fn names() -> impl Iterator<Item = &'static str> {
        table::ALL.iter().map(|kind| kind.name)
    }

    /// Its number as it is written: `9.001`.
    #[must_use]
    pub fn number(&self) -> String {
        self.sub.map_or_else(
            || self.main.to_string(),
            |sub| format!("{}.{sub:03}", self.main),
        )
    }

    /// Whether a device says with `payload` that it has no value at the moment.
    #[must_use]
    pub fn is_missing(&self, payload: &Payload) -> bool {
        self.main == 9 && is_invalid(payload)
    }

    /// Read what a telegram says.
    ///
    /// # Errors
    /// It is no value of this type: it has another length, or a number that
    /// this type does not have.
    pub fn read(&self, payload: &Payload) -> Result<Reading> {
        let Payload::Bytes(bytes) = payload else {
            return Err(self.unfit());
        };
        let whole = |number: i64| Ok(Reading::Whole(number));
        let one = || match bytes.as_slice() {
            [byte] => Ok(*byte),
            _ => Err(self.unfit()),
        };
        let reading = match (self.main, self.sub) {
            (4, _) => Ok(Reading::Text(
                dpt4::decode(bytes)?.map_or_else(String::new, String::from),
            )),
            (5, Some(1)) => whole(dpt5::decode_scaling(one()?).round_ties_even() as i64),
            (5, Some(3)) => whole(dpt5::decode_angle(one()?).round_ties_even() as i64),
            (5, _) => whole(i64::from(one()?)),
            (6, _) => whole(i64::from(dpt6::decode(bytes)?)),
            (7, sub) => whole(i64::from(dpt7::decode(bytes)?) * steps(sub)),
            (8, Some(10)) => Ok(Reading::Decimal(f64::from(dpt8::decode(bytes)?) / 100.0)),
            (8, sub) => whole(i64::from(dpt8::decode(bytes)?) * steps(sub)),
            (9, _) => Ok(Reading::Decimal(dpt9::decode(bytes)?)),
            (12, _) => whole(i64::from(dpt12::decode(bytes)?)),
            (13, _) => whole(i64::from(dpt13::decode(bytes)?)),
            (14, _) => Ok(Reading::Decimal(seven_digits(dpt14::decode(bytes)?))),
            (16, _) => dpt16::decode_latin1(bytes).map(Reading::Text),
            (17, _) => whole(i64::from(dpt17::decode(bytes)?)),
            (29, _) => whole(dpt29::decode(bytes)?),
            // A language is written with small letters, a region with large ones.
            (234, Some(1)) => dpt234::decode(bytes).map(Reading::Text),
            (234, _) => Ok(Reading::Text(dpt234::decode(bytes)?.to_uppercase())),
            _ => Err(self.unfit()),
        }?;
        let number = match &reading {
            Reading::Whole(number) => *number as f64,
            Reading::Decimal(number) => *number,
            Reading::Text(_) => return Ok(reading),
        };
        match self.limits {
            Some((least, most)) if !(least..=most).contains(&number) => Err(self.unfit()),
            _ => Ok(reading),
        }
    }

    fn unfit(&self) -> KnxError {
        KnxError::Conversion(format!("this is no value of the type {}", self.name))
    }
}

/// Whether it is what stands for no value among the numbers of two bytes with a
/// point.
pub(crate) fn is_invalid(payload: &Payload) -> bool {
    *payload == Payload::Bytes(dpt9::INVALID.to_vec())
}

/// Times in steps of ten and of a hundred milliseconds.
const fn steps(sub: Option<u16>) -> i64 {
    match sub {
        Some(3) => 10,
        Some(4) => 100,
        _ => 1,
    }
}

/// `value` with the seven digits a number of four bytes has: what is behind
/// them comes from writing it with other digits.
fn seven_digits(value: f32) -> f64 {
    let shown = format!("{value:.6e}");
    shown.parse().unwrap_or_else(|_| f64::from(value))
}

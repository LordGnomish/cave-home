// SPDX-License-Identifier: Apache-2.0
//! The messages of Modbus TCP, as bytes.
//!
//! Before each message stand the number of the question (two bytes), two bytes
//! that are 0 for Modbus, how many bytes follow (two bytes), and the unit (one
//! byte, which counts among those that follow). An answer has the number and
//! the unit of its question.

use super::{MOST_READ, MOST_WRITTEN, ModbusError};
use std::fmt;

/// The bytes before each message.
pub const HEAD: usize = 7;

/// The most bytes a message has.
const LONGEST: usize = 253;

const HOLDING: u8 = 3;
const INPUT: u8 = 4;
const WRITE_ONE: u8 = 6;
const WRITE: u8 = 16;
/// Stands with the function in the answer of a device that refuses.
const REFUSED: u8 = 0x80;

/// Why a device does not do something: its exception code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 1: it has no such function.
    NoSuchFunction,
    /// 2: it has no such register, or not so many behind it.
    NoSuchAddress,
    /// 3: the question is none.
    NoSuchValue,
    /// 4: something has gone wrong in it.
    Failed,
    /// 5: it has begun, and will take a while.
    Working,
    /// 6: it is busy.
    Busy,
    /// 10: what is between here and the device has no way to it.
    NoWay,
    /// 11: the device behind it does not answer.
    NobodyBehind,
    Other(u8),
}

impl From<u8> for Refusal {
    fn from(code: u8) -> Self {
        match code {
            1 => Self::NoSuchFunction,
            2 => Self::NoSuchAddress,
            3 => Self::NoSuchValue,
            4 => Self::Failed,
            5 => Self::Working,
            6 => Self::Busy,
            10 => Self::NoWay,
            11 => Self::NobodyBehind,
            code => Self::Other(code),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSuchFunction => "it has no such function",
            Self::NoSuchAddress => "it has nothing in that place",
            Self::NoSuchValue => "it does not understand the question",
            Self::Failed => "something has gone wrong in it",
            Self::Working => "it needs more time",
            Self::Busy => "it is busy",
            Self::NoWay | Self::NobodyBehind => "the device behind it cannot be reached",
            Self::Other(code) => return write!(f, "reason {code}"),
        })
    }
}

/// What a device is asked for.
#[derive(Debug, Clone, Copy)]
pub enum Request<'a> {
    Holding { first: u16, count: u16 },
    Input { first: u16, count: u16 },
    WriteOne { address: u16, value: u16 },
    Write { first: u16, values: &'a [u16] },
}

impl Request<'_> {
    /// Whether it changes nothing in the device.
    pub const fn is_question(&self) -> bool {
        matches!(self, Self::Holding { .. } | Self::Input { .. })
    }

    /// Whether a device can be asked for it.
    pub fn check(&self) -> Result<(), ModbusError> {
        let (first, count, most) = match self {
            Self::Holding { first, count } | Self::Input { first, count } => {
                (*first, usize::from(*count), usize::from(MOST_READ))
            }
            Self::WriteOne { .. } => return Ok(()),
            Self::Write { first, values } => (*first, values.len(), MOST_WRITTEN),
        };
        // The last register there can be has the number 65535.
        let fits = usize::from(first) + count <= usize::from(u16::MAX) + 1;
        if (1..=most).contains(&count) && fits {
            Ok(())
        } else {
            Err(ModbusError::NotPossible)
        }
    }

    const fn function(&self) -> u8 {
        match self {
            Self::Holding { .. } => HOLDING,
            Self::Input { .. } => INPUT,
            Self::WriteOne { .. } => WRITE_ONE,
            Self::Write { .. } => WRITE,
        }
    }

    /// The two numbers behind the function: the first register, and how many,
    /// or what is to be in it.
    fn numbers(&self) -> [u16; 2] {
        match self {
            Self::Holding { first, count } | Self::Input { first, count } => [*first, *count],
            Self::WriteOne { address, value } => [*address, *value],
            Self::Write { first, values } => {
                [*first, u16::try_from(values.len()).unwrap_or(u16::MAX)]
            }
        }
    }

    /// The whole message, with what stands before it.
    pub fn message(&self, number: u16, unit: u8) -> Vec<u8> {
        let mut body = vec![self.function()];
        body.extend(self.numbers().into_iter().flat_map(u16::to_be_bytes));
        if let Self::Write { values, .. } = self {
            body.push(u8::try_from(values.len() * 2).unwrap_or(u8::MAX));
            body.extend(values.iter().copied().flat_map(u16::to_be_bytes));
        }
        let length = u16::try_from(body.len() + 1).unwrap_or(u16::MAX);
        let mut message = Vec::with_capacity(HEAD + body.len());
        message.extend(number.to_be_bytes());
        message.extend([0, 0]);
        message.extend(length.to_be_bytes());
        message.push(unit);
        message.append(&mut body);
        message
    }

    /// The registers in `answer`, which are none for an order.
    pub fn read(&self, answer: &[u8]) -> Result<Vec<u16>, ModbusError> {
        let (function, rest) = answer.split_first().ok_or(ModbusError::Strange)?;
        if *function == self.function() | REFUSED {
            let code = rest.first().ok_or(ModbusError::Strange)?;
            return Err(ModbusError::Refused(Refusal::from(*code)));
        }
        if *function != self.function() {
            return Err(ModbusError::Strange);
        }
        if self.is_question() {
            let [_, count] = self.numbers();
            let (length, values) = rest.split_first().ok_or(ModbusError::Strange)?;
            let is_whole = usize::from(*length) == values.len();
            if !is_whole || values.len() != usize::from(count) * 2 {
                return Err(ModbusError::Strange);
            }
            let values = values.chunks_exact(2);
            return Ok(values
                .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
                .collect());
        }
        // The device says what it has done.
        if rest
            .iter()
            .copied()
            .eq(self.numbers().into_iter().flat_map(u16::to_be_bytes))
        {
            Ok(Vec::new())
        } else {
            Err(ModbusError::Strange)
        }
    }
}

/// How long the answer behind `head` is, if it is the one to the question
/// `number` for `unit`.
pub fn length(head: [u8; HEAD], number: u16, unit: u8) -> Result<usize, ModbusError> {
    let word = |at: usize| u16::from_be_bytes([head[at], head[at + 1]]);
    let length = usize::from(word(4));
    let is_answer = word(0) == number && word(2) == 0 && head[6] == unit;
    // The unit is among them.
    match length.checked_sub(1) {
        Some(length) if is_answer && (1..=LONGEST).contains(&length) => Ok(length),
        _ => Err(ModbusError::Strange),
    }
}

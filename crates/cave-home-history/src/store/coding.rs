// SPDX-License-Identifier: Apache-2.0
//! A run of states or averages in as few bits as is simple.
//!
//! The way of Gorilla (Pelkonen and others, "Gorilla: A Fast, Scalable,
//! In-Memory Time Series Database", VLDB 2015), which `InfluxDB` uses as well: a
//! time as the difference to the difference before, an `f64` as the XOR with
//! the one before. Most devices say decimals, `21.5`, and those are kept as
//! the difference of their digits, which takes less.

use super::bits::{BitReader, BitWriter, ByteReader, ByteWriter, unzigzag, zigzag};
use super::value::{Entry, Number, Parts, Value};
use super::window::Window;
use std::sync::Arc;

/// How wide a difference may be: a `1` for each width that is too narrow,
/// then a `0`, then the difference. The first width is none, for no
/// difference; after the last one there are 64 bits.
type Widths = [u8; 4];

const TIMES: Widths = [9, 14, 25, 34];
const DIGITS: Widths = [3, 6, 10, 20];

fn push_difference(bits: &mut BitWriter, difference: i64, widths: Widths) {
    let value = zigzag(difference);
    if value == 0 {
        return bits.push(0, 1);
    }
    for (width, ones) in widths.into_iter().zip(1_u8..) {
        if value >> width == 0 {
            bits.push((1 << (ones + 1)) - 2, ones + 1);
            return bits.push(value, width);
        }
    }
    bits.push(0b1_1111, 5);
    bits.push(value, 64);
}

fn take_difference(bits: &mut BitReader<'_>, widths: Widths) -> Option<i64> {
    if !bits.flag()? {
        return Some(0);
    }
    for width in widths {
        if !bits.flag()? {
            return bits.take(width).map(unzigzag);
        }
    }
    bits.take(64).map(unzigzag)
}

/// Whole numbers that grow by about the same each time.
#[derive(Debug, Default)]
struct Steps {
    last: i64,
    step: i64,
}

impl Steps {
    fn push(&mut self, bits: &mut BitWriter, value: i64) {
        let step = value.wrapping_sub(self.last);
        push_difference(bits, step.wrapping_sub(self.step), TIMES);
        (self.last, self.step) = (value, step);
    }

    fn take(&mut self, bits: &mut BitReader<'_>) -> Option<i64> {
        self.step = self.step.wrapping_add(take_difference(bits, TIMES)?);
        self.last = self.last.wrapping_add(self.step);
        Some(self.last)
    }
}

/// Numbers, each by its difference to the one before.
#[derive(Debug, Default)]
struct Numbers {
    digits: i64,
    decimals: u8,
    float: u64,
    /// Where the bits that differ were the last time: the zeros before them,
    /// and how many they are.
    place: Option<(u8, u8)>,
}

impl Numbers {
    /// The digits before with `decimals` decimals.
    const fn with_decimals(&mut self, decimals: u8) {
        while self.decimals < decimals {
            self.digits = self.digits.wrapping_mul(10);
            self.decimals += 1;
        }
        while self.decimals > decimals {
            self.digits /= 10;
            self.decimals -= 1;
        }
    }

    fn push(&mut self, bits: &mut BitWriter, number: Number) {
        match number.parts() {
            Parts::Decimal { digits, decimals } => {
                if decimals == self.decimals {
                    bits.push(0b00, 2);
                } else {
                    bits.push(0b01, 2);
                    bits.push(u64::from(decimals), 4);
                    self.with_decimals(decimals);
                }
                push_difference(bits, digits.wrapping_sub(self.digits), DIGITS);
                self.digits = digits;
            }
            Parts::Float(value) => {
                bits.push(1, 1);
                self.push_float(bits, value.to_bits());
            }
        }
    }

    fn push_float(&mut self, bits: &mut BitWriter, float: u64) {
        let differs = float ^ self.float;
        self.float = float;
        if differs == 0 {
            return bits.push(0, 1);
        }
        // Six bits say up to 63 zeros, and there is a bit that is not.
        let zeros = u8::try_from(differs.leading_zeros()).unwrap_or(0);
        let after = u8::try_from(differs.trailing_zeros()).unwrap_or(0);
        if let Some((before, width)) = self.place {
            if zeros >= before && after >= 64 - before - width {
                bits.push(0b10, 2);
                return bits.push(differs >> (64 - before - width), width);
            }
        }
        let width = 64 - zeros - after;
        bits.push(0b11, 2);
        bits.push(u64::from(zeros), 6);
        bits.push(u64::from(width - 1), 6);
        bits.push(differs >> after, width);
        self.place = Some((zeros, width));
    }

    fn take(&mut self, bits: &mut BitReader<'_>) -> Option<Number> {
        if bits.flag()? {
            return self.take_float(bits);
        }
        if bits.flag()? {
            let decimals = u8::try_from(bits.take(4)?).ok()?;
            self.with_decimals(decimals);
        }
        let difference = take_difference(bits, DIGITS)?;
        self.digits = self.digits.wrapping_add(difference);
        Some(Number::decimal(self.digits, self.decimals))
    }

    fn take_float(&mut self, bits: &mut BitReader<'_>) -> Option<Number> {
        if bits.flag()? {
            if bits.flag()? {
                let zeros = u8::try_from(bits.take(6)?).ok()?;
                let width = u8::try_from(bits.take(6)?).ok()? + 1;
                self.place = Some((zeros, width));
            }
            let (zeros, width) = self.place?;
            let after = 64_u8.checked_sub(zeros)?.checked_sub(width)?;
            self.float ^= bits.take(width)? << after;
        }
        let value = f64::from_bits(self.float);
        value.is_finite().then(|| Number::from(value))
    }
}

/// How many bits tell `count` things apart.
fn width_for(count: usize) -> u8 {
    let highest = count.saturating_sub(1);
    u8::try_from(usize::BITS - highest.leading_zeros()).unwrap_or(64)
}

const NOTHING: u64 = 0;
const NUMBER: u64 = 1;
const WORD: u64 = 2;

const fn kind(value: &Value) -> u64 {
    match value {
        Value::Nothing => NOTHING,
        Value::Number(_) => NUMBER,
        Value::Word(_) => WORD,
    }
}

/// `states` in the order of their times. `word_id` gives a word its place in
/// the dictionary of the file.
pub fn encode_states(states: &[Entry], word_id: &mut dyn FnMut(&Arc<str>) -> usize) -> Vec<u8> {
    let mut words: Vec<&Arc<str>> = Vec::new();
    for state in states {
        if let Value::Word(word) = &state.value {
            if !words.contains(&word) {
                words.push(word);
            }
        }
    }
    let mut head = ByteWriter::default();
    head.size(words.len());
    for word in &words {
        head.size(word_id(word));
    }
    let only = states.first().map_or(NOTHING, |first| kind(&first.value));
    let is_mixed = states.iter().any(|state| kind(&state.value) != only);

    let mut bits = BitWriter::default();
    bits.push(u64::from(is_mixed), 1);
    bits.push(only, 2);
    let width = width_for(words.len());
    let (mut times, mut numbers) = (Steps::default(), Numbers::default());
    for state in states {
        times.push(&mut bits, state.at);
        if is_mixed {
            bits.push(kind(&state.value), 2);
        }
        match &state.value {
            Value::Nothing => {}
            Value::Number(number) => numbers.push(&mut bits, *number),
            Value::Word(word) => {
                let place = words.iter().position(|w| *w == word).unwrap_or(0);
                bits.push(place as u64, width);
            }
        }
    }
    head.0.extend(bits.finish());
    head.0
}

/// The `count` states in `block`. `dictionary` has the words of the file.
pub fn decode_states(block: &[u8], count: usize, dictionary: &[Arc<str>]) -> Option<Vec<Entry>> {
    let mut head = ByteReader(block);
    let words = (0..head.count()?)
        .map(|_| dictionary.get(head.size()?))
        .collect::<Option<Vec<_>>>()?;
    let mut bits = BitReader::new(head.0);
    let is_mixed = bits.flag()?;
    let only = bits.take(2)?;
    let width = width_for(words.len());
    let (mut times, mut numbers) = (Steps::default(), Numbers::default());
    let mut state = || {
        let at = times.take(&mut bits)?;
        let kind = if is_mixed { bits.take(2)? } else { only };
        let value = match kind {
            NOTHING => Value::Nothing,
            NUMBER => Value::Number(numbers.take(&mut bits)?),
            WORD => {
                let place = usize::try_from(bits.take(width)?).ok()?;
                Value::Word(Arc::clone(words.get(place)?))
            }
            _ => return None,
        };
        Some(Entry { at, value })
    };
    (0..count).map(|_| state()).collect()
}

/// `windows` of `width` milliseconds, in the order of their times. Each begins
/// at a multiple of `step`.
pub fn encode_windows(windows: &[Window], step: i64, width: i64) -> Vec<u8> {
    let mut bits = BitWriter::default();
    let (mut places, mut changes) = (Steps::default(), Steps::default());
    let mut columns: [Numbers; 4] = Default::default();
    for window in windows {
        places.push(&mut bits, window.start.div_euclid(step));
        let is_full = window.covered == width;
        bits.push(u64::from(is_full), 1);
        if !is_full {
            bits.push(window.covered.unsigned_abs(), COVERED);
        }
        changes.push(&mut bits, i64::from(window.changes));
        let numbers = [window.mean, window.smallest, window.largest, window.growth];
        for (column, number) in columns.iter_mut().zip(numbers) {
            column.push(&mut bits, number);
        }
    }
    bits.finish()
}

/// Bits for the milliseconds of an hour.
const COVERED: u8 = 22;

/// The `count` windows in `block`.
pub fn decode_windows(block: &[u8], count: usize, step: i64, width: i64) -> Option<Vec<Window>> {
    let mut bits = BitReader::new(block);
    let (mut places, mut changes) = (Steps::default(), Steps::default());
    let mut columns: [Numbers; 4] = Default::default();
    let mut window = || {
        let start = places.take(&mut bits)?.checked_mul(step)?;
        let covered = if bits.flag()? {
            width
        } else {
            i64::try_from(bits.take(COVERED)?).ok()?
        };
        let changes = u32::try_from(changes.take(&mut bits)?).ok()?;
        let [mean, smallest, largest, growth] = &mut columns;
        Some(Window {
            start,
            covered,
            changes,
            mean: mean.take(&mut bits)?,
            smallest: smallest.take(&mut bits)?,
            largest: largest.take(&mut bits)?,
            growth: growth.take(&mut bits)?,
        })
    };
    (0..count).map(|_| window()).collect()
}

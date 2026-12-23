// SPDX-License-Identifier: Apache-2.0
//! What is written is what is read: numbers, states and averages.

use super::support::{Dice, TestResult};
use crate::store::bits::{BitReader, BitWriter};
use crate::store::coding::{decode_states, decode_windows, encode_states, encode_windows};
use crate::store::value::{Entry, Number, Value};
use crate::store::window::Window;

fn number(text: &str) -> Result<Number, String> {
    Number::parse(text).ok_or_else(|| format!("{text} is no number"))
}

#[test]
fn a_number_comes_back_as_it_was_written() -> TestResult {
    for text in [
        "0",
        "21",
        "21.5",
        "21.50",
        "-3.25",
        "-0.5",
        "0.001",
        "1013",
        "9007199254740992",
        "21.299999999999997",
    ] {
        assert_eq!(number(text)?.to_string(), text);
    }
    assert!((number("21.50")?.value() - 21.5).abs() < f64::EPSILON);
    assert!((number("1e3")?.value() - 1000.0).abs() < f64::EPSILON);
    Ok(())
}

#[test]
fn what_only_looks_like_a_number_is_none() {
    // A code, a telephone number, more digits than a number can hold.
    for text in [
        "",
        "-",
        ".",
        "5.",
        ".5",
        "007",
        "+491234",
        "12345678901234567890",
        "NaN",
        "inf",
        "1e999",
        "21 °C",
        "on",
        "1_000",
        "0x10",
    ] {
        assert_eq!(Number::parse(text), None, "{text}");
    }
}

#[test]
fn bits_come_back_in_their_order() {
    let mut dice = Dice::new(1);
    let mut written = BitWriter::default();
    let mut expected = Vec::new();
    for _ in 0..5_000 {
        let width = u8::try_from(dice.below(65)).unwrap_or(64);
        let mask = if width == 64 {
            u64::MAX
        } else {
            (1 << width) - 1
        };
        let value = dice.next() & mask;
        written.push(value, width);
        expected.push((value, width));
    }
    let bytes = written.finish();
    let mut reader = BitReader::new(&bytes);
    for (value, width) in expected {
        assert_eq!(reader.take(width), Some(value));
    }
    // The rest of the last byte, and nothing after that.
    assert_eq!(reader.take(8), None);
}

fn any_value(dice: &mut Dice) -> Value {
    match dice.below(9) {
        0 => Value::Nothing,
        1 => Value::Word("on".into()),
        2 => Value::Word("off".into()),
        3 => Value::Number(Number::from(f64::from_bits(dice.next() >> 2))),
        4 => Value::Number(Number::decimal(dice.below(1 << 53) - (1 << 52), 15)),
        _ => {
            let decimals = u8::try_from(dice.below(4)).unwrap_or(0);
            Value::Number(Number::decimal(dice.below(4_000) - 2_000, decimals))
        }
    }
}

#[test]
fn states_of_every_kind_come_back() {
    let mut dice = Dice::new(2);
    for round in 0..200 {
        let mut at = dice.below(1 << 41) - (1 << 40);
        let mut states = Vec::new();
        for _ in 0..=dice.below(300) {
            let longest = if dice.once_in(5) { 1 << 33 } else { 30_000 };
            at += 1 + dice.below(longest);
            states.push(Entry {
                at,
                value: any_value(&mut dice),
            });
        }
        let mut words = Vec::new();
        let block = encode_states(&states, &mut |word| {
            let known = words.iter().position(|w| w == word);
            known.unwrap_or_else(|| {
                words.push(word.clone());
                words.len() - 1
            })
        });
        let read = decode_states(&block, states.len(), &words);
        assert_eq!(read.as_ref(), Some(&states), "round {round}");
        // Half of it is an error and no panic.
        let half = &block[..block.len() / 2];
        assert_ne!(decode_states(half, states.len(), &words), Some(states));
    }
}

#[test]
fn a_thermometer_needs_three_bytes_for_a_change() {
    let mut dice = Dice::new(3);
    let (mut at, mut tenths) = (1_766_000_000_000, 215);
    let mut states = Vec::new();
    for _ in 0..1_000 {
        at += 29_900 + dice.below(200);
        tenths += dice.below(5) - 2;
        states.push(Entry {
            at,
            value: Value::Number(Number::decimal(tenths, 1)),
        });
    }
    let block = encode_states(&states, &mut |_| 0);
    assert!(block.len() < 3_000, "{} bytes", block.len());
}

#[test]
fn averages_come_back() {
    let mut dice = Dice::new(4);
    for (step, width) in [(300_000, 300_000), (900_000, 3_600_000)] {
        let mut start = dice.below(1 << 20) * step;
        let mut windows = Vec::new();
        for _ in 0..500 {
            start += step
                * (1 + if dice.once_in(9) {
                    dice.below(5_000)
                } else {
                    0
                });
            let mut any = || Number::decimal(dice.below(100_000) - 50_000, 3);
            let (mean, smallest, largest, growth) = (any(), any(), any(), any());
            windows.push(Window {
                start,
                covered: if dice.once_in(3) {
                    1 + dice.below(width)
                } else {
                    width
                },
                changes: u32::try_from(dice.below(400)).unwrap_or(0),
                mean,
                smallest,
                largest,
                growth,
            });
        }
        let block = encode_windows(&windows, step, width);
        assert_eq!(
            decode_windows(&block, windows.len(), step, width),
            Some(windows.clone())
        );
        assert_eq!(
            decode_windows(&block[..9], windows.len(), step, width),
            None
        );
    }
}

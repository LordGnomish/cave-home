// SPDX-License-Identifier: Apache-2.0
//! How values are written: appendix A.12 of the Matter core specification, and
//! what must not be read.

use crate::{TestResult, hex};
use cave_home_matter::tlv::{MOST_LEVELS, Tag, Value};

/// The examples of the specification without the names of values.
fn examples() -> Vec<(Value, &'static str)> {
    vec![
        (Value::Bool(false), "08"),
        (Value::Bool(true), "09"),
        (Value::Signed(42), "00 2a"),
        (Value::Signed(-17), "00 ef"),
        (Value::Unsigned(42), "04 2a"),
        (Value::Signed(-170_000), "02 f0 67 fd ff"),
        (
            Value::Signed(40_000_000_000),
            "03 00 90 2f 50 09 00 00 00",
        ),
        (Value::from("Hello!"), "0c 06 48 65 6c 6c 6f 21"),
        (Value::from("Tschüs"), "0c 07 54 73 63 68 c3 bc 73"),
        (Value::Bytes(vec![0, 1, 2, 3, 4]), "10 05 00 01 02 03 04"),
        (Value::Null, "14"),
        (Value::Float(0.0), "0a 00 00 00 00"),
        (Value::Float(1.0 / 3.0), "0a ab aa aa 3e"),
        (Value::Float(17.9), "0a 33 33 8f 41"),
        (Value::Float(f32::INFINITY), "0a 00 00 80 7f"),
        (Value::Double(0.0), "0b 00 00 00 00 00 00 00 00"),
        (Value::Double(1.0 / 3.0), "0b 55 55 55 55 55 55 d5 3f"),
        (Value::Double(17.9), "0b 66 66 66 66 66 e6 31 40"),
        (Value::Struct(vec![]), "15 18"),
        (Value::Array(vec![]), "16 18"),
        (Value::List(vec![]), "17 18"),
        (
            Value::Struct(vec![
                (Tag::Context(0), Value::Signed(42)),
                (Tag::Context(1), Value::Signed(-17)),
            ]),
            "15 20 00 2a 20 01 ef 18",
        ),
        (
            Value::Array((0..5).map(Value::Signed).collect()),
            "16 00 00 00 01 00 02 00 03 00 04 18",
        ),
        (
            Value::List(vec![
                (Tag::Anonymous, Value::Signed(1)),
                (Tag::Context(0), Value::Signed(42)),
                (Tag::Anonymous, Value::Signed(2)),
                (Tag::Anonymous, Value::Signed(3)),
                (Tag::Context(0), Value::Signed(-17)),
            ]),
            "17 00 01 20 00 2a 00 02 00 03 20 00 ef 18",
        ),
        (
            Value::Array(vec![
                Value::Signed(42),
                Value::Signed(-170_000),
                Value::Struct(vec![]),
                Value::Float(17.9),
                Value::from("Hello!"),
            ]),
            "16 00 2a 02 f0 67 fd ff 15 18 0a 33 33 8f 41 0c 06 48 65 6c 6c 6f 21 18",
        ),
    ]
}

#[test]
fn values_are_written_and_read_as_in_the_specification() -> TestResult {
    for (value, bytes) in examples() {
        let bytes = hex(bytes)?;
        assert_eq!(value.to_bytes(), bytes, "{value:?}");
        assert_eq!(Value::from_bytes(&bytes)?, value, "{bytes:02x?}");
    }
    Ok(())
}

#[test]
fn names_are_written_and_read_as_in_the_specification() -> TestResult {
    let one = |tag| Value::Struct(vec![(tag, Value::Unsigned(42))]);
    for (tag, bytes) in [
        (Tag::Context(1), "24 01 2a"),
        (Tag::Common(1), "44 01 00 2a"),
        (Tag::Common(100_000), "64 a0 86 01 00 2a"),
        (Tag::Implicit(1), "84 01 00 2a"),
        (Tag::Implicit(100_000), "a4 a0 86 01 00 2a"),
        (Tag::Full(0xFFF1, 0xDEED, 1), "c4 f1 ff ed de 01 00 2a"),
        (
            Tag::Full(0xFFF1, 0xDEED, 0xAA55_FEED),
            "e4 f1 ff ed de ed fe 55 aa 2a",
        ),
    ] {
        let bytes = hex(&format!("15 {bytes} 18"))?;
        assert_eq!(one(tag).to_bytes(), bytes, "{tag:?}");
        assert_eq!(Value::from_bytes(&bytes)?, one(tag), "{bytes:02x?}");
    }
    Ok(())
}

/// A number is written as short as it can be, and a longer form is read.
#[test]
fn the_length_of_a_number_says_nothing_about_it() -> TestResult {
    for (number, bytes) in [
        (0xFF, "04 ff"),
        (0x100, "05 00 01"),
        (0xFFFF, "05 ff ff"),
        (0x1_0000, "06 00 00 01 00"),
        (0xFFFF_FFFF, "06 ff ff ff ff"),
        (0x1_0000_0000, "07 00 00 00 00 01 00 00 00"),
        (u64::MAX, "07 ff ff ff ff ff ff ff ff"),
    ] {
        assert_eq!(Value::Unsigned(number).to_bytes(), hex(bytes)?);
        assert_eq!(Value::from_bytes(&hex(bytes)?)?, Value::Unsigned(number));
    }
    for (number, bytes) in [
        (-128, "00 80"),
        (-129, "01 7f ff"),
        (128, "01 80 00"),
        (i64::MIN, "03 00 00 00 00 00 00 00 80"),
    ] {
        assert_eq!(Value::Signed(number).to_bytes(), hex(bytes)?);
        assert_eq!(Value::from_bytes(&hex(bytes)?)?, Value::Signed(number));
    }
    for bytes in ["05 2a 00", "06 2a 00 00 00", "07 2a 00 00 00 00 00 00 00"] {
        assert_eq!(Value::from_bytes(&hex(bytes)?)?, Value::Unsigned(42));
    }
    for (bytes, text) in [("0d 02 00 48 69", "Hi"), ("0e 02 00 00 00 48 69", "Hi")] {
        assert_eq!(Value::from_bytes(&hex(bytes)?)?, Value::from(text));
    }
    let long = Value::Bytes(vec![7; 256]);
    assert_eq!(long.to_bytes().get(..3), Some(&hex("11 00 01")?[..]));
    assert_eq!(Value::from_bytes(&long.to_bytes())?, long);
    Ok(())
}

#[test]
fn what_is_not_a_value_is_refused() -> TestResult {
    for bytes in [
        "",
        "04",
        "05 2a",
        // A text and bytes longer than what follows.
        "0c 06 48 65",
        "13 ff ff ff ff ff ff ff ff 00",
        // No UTF-8.
        "0c 02 c3 28",
        // Nothing ends the structure, and an end where nothing began.
        "15 24 00 01",
        "18",
        "38 01",
        // A name inside an array, none inside a structure.
        "16 24 00 01 18",
        "15 04 01 18",
        // Something behind the value.
        "04 2a 04",
        // No such type.
        "1f",
    ] {
        assert!(Value::from_bytes(&hex(bytes)?).is_err(), "`{bytes}`");
    }
    Ok(())
}

/// How deep values can be in each other is up to who sends them.
#[test]
fn there_is_an_end_to_levels() {
    let nested = |levels: usize| {
        let mut bytes = vec![0x16; levels];
        bytes.extend(vec![0x18; levels]);
        Value::from_bytes(&bytes)
    };
    assert!(nested(MOST_LEVELS).is_ok());
    assert!(nested(MOST_LEVELS + 1).is_err());
    assert!(nested(100_000).is_err());
}

#[test]
fn a_value_is_asked_for_what_is_in_it() -> TestResult {
    let value = Value::structure([
        (0, Some(Value::from(7_u16))),
        (1, None),
        (2, Some(Value::from("lamp"))),
        (3, Some(Value::Bytes(vec![1, 2]))),
        (4, Some(Value::Array(vec![Value::Null]))),
        (5, Some(Value::Signed(9))),
        (6, Some(Value::Bool(true))),
    ]);
    let read = Value::from_bytes(&value.to_bytes())?;
    assert_eq!(read.get(0).and_then(Value::number::<u16>), Some(7));
    assert_eq!(read.get(0).and_then(Value::number::<u8>), Some(7));
    assert_eq!(read.get(1), None);
    assert_eq!(read.get(2).and_then(Value::text), Some("lamp"));
    assert_eq!(read.get(3).and_then(Value::bytes), Some(&[1, 2][..]));
    assert_eq!(read.get(4).and_then(Value::items).map(<[_]>::len), Some(1));
    // Some devices write a number that has no sign as one that could have one.
    assert_eq!(read.get(5).and_then(Value::number::<u8>), Some(9));
    assert_eq!(read.get(6).and_then(Value::truth), Some(true));
    assert_eq!(Value::Signed(-1).number::<u8>(), None);
    assert_eq!(Value::Unsigned(300).number::<u8>(), None);
    assert_eq!(Value::Unsigned(7).get(0), None);
    Ok(())
}

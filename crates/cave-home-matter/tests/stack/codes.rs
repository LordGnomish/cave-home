// SPDX-License-Identifier: Apache-2.0
//! The code on the box of a device: the digits and the text of the square code.

use crate::TestResult;
use cave_home_matter::codes::{Discriminator, SetupCode};
use cave_home_matter::setup_payload::verhoeff_compute_check;

/// The digits, the first bits of the discriminator, the passcode, and the
/// numbers of the maker and the product.
type Example = (&'static str, u8, u32, Option<(u16, u16)>);

/// `src/setup_payload/tests/TestManualCode.cpp`: the codes without their last
/// digit, and what is in them.
const DIGITS: [Example; 7] = [
    ("2412950753", 0xA, 12_345_679, None),
    ("64129507530000100001", 0xA, 12_345_679, Some((1, 1))),
    (
        "64129507534536714526",
        0xA,
        12_345_679,
        Some((45_367, 14_526)),
    ),
    ("52927623630456200032", 0x5, 38_728_284, Some((4_562, 32))),
    ("40000100000000100001", 0, 1, Some((1, 1))),
    ("0000010000", 0, 1, None),
    // A device that is asked for with a long code and does not say who made it.
    ("64129507530000000000", 0xA, 12_345_679, None),
];

#[test]
fn the_digits_say_what_the_reference_implementation_reads_in_them() -> TestResult {
    for (digits, short, passcode, maker) in DIGITS {
        let code = format!("{digits}{}", verhoeff_compute_check(digits));
        let code: SetupCode = code.parse()?;
        assert_eq!(code.passcode, passcode, "{digits}");
        assert_eq!(code.discriminator, Discriminator::Short(short), "{digits}");
        assert_eq!(code.maker, maker, "{digits}");
    }
    Ok(())
}

/// The code of every example of connectedhomeip and of matter.js.
#[test]
fn the_best_known_code_is_understood_however_it_is_typed() -> TestResult {
    for typed in [
        "34970112332",
        "3497-011-2332",
        "3497 011 2332",
        " 3497-0112332\n",
        "MT:Y.K9042C00KA0648G00",
        "mt:y.k9042c00ka0648g00",
    ] {
        let code: SetupCode = typed.parse()?;
        assert_eq!(code.passcode, 20_202_021, "{typed}");
        assert!(code.discriminator.matches(3840), "{typed}");
        assert!(!code.discriminator.matches(0x0EFF), "{typed}");
    }
    let square: SetupCode = "MT:Y.K9042C00KA0648G00".parse()?;
    assert_eq!(square.discriminator, Discriminator::Long(3840));
    assert!(
        !square.discriminator.matches(3841),
        "it says all twelve bits"
    );
    Ok(())
}

#[test]
fn a_typing_mistake_is_named_and_the_code_is_not_repeated() -> TestResult {
    for typed in [
        "",
        "3497011233",
        "34970112333",
        "34970112323",
        // The first digit says that more digits follow, and there are none.
        "50669324661",
        // It says that there are none, and there are.
        "241295075345367145261",
        "MT:Y.K9042C00KA0648G0",
        "MT:hello",
        "lamp",
        "３４９７０１１２３３２",
    ] {
        let Err(error) = typed.parse::<SetupCode>() else {
            return Err(format!("`{typed}` was taken for a code").into());
        };
        let text = error.to_string();
        assert!(typed.is_empty() || !text.contains(typed), "{text}");
        assert!(!text.contains("Verhoeff"), "{text}");
    }
    Ok(())
}

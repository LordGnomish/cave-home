// SPDX-License-Identifier: Apache-2.0
//! The code of a household, and who has been wrong about it.

use crate::TestResult;
use crate::drawn::Drawn;
use cave_home_tries::{CodeCredential, CodeError, CodeVerdict, LockCode};

/// Every length, and at each place each character of ASCII among digits.
#[test]
fn four_to_twelve_digits_are_a_code_and_nothing_else_is() -> TestResult {
    let mut codes = 0;
    for length in 0..=16 {
        let digits = "7".repeat(length);
        let fits = (4..=12).contains(&length);
        assert_eq!(LockCode::parse(&digits).is_ok(), fits, "{digits}");
        for place in 0..length {
            for other in 0..=0x7f_u8 {
                let mut typed = digits.clone().into_bytes();
                typed[place] = other;
                let typed = String::from_utf8(typed)?;
                let code = LockCode::parse(&typed);
                let is_code = fits && other.is_ascii_digit();
                assert_eq!(code.is_ok(), is_code, "{typed:?}");
                if let Ok(code) = code {
                    let shown = format!("LockCode {{ len: {length}, .. }}");
                    assert_eq!(format!("{code:?}"), shown);
                    codes += 1;
                }
            }
        }
    }
    assert_eq!(codes, (4..=12).sum::<usize>() * 10);
    // Digits of other alphabets are none on a keypad.
    for typed in ["٤٧١١", "４７１１", "⁴⁷¹¹"] {
        assert_eq!(LockCode::parse(typed), Err(CodeError::NotDigits), "{typed}");
    }
    Ok(())
}

/// All codes of four digits, and drawn ones of each other length.
#[test]
fn a_log_shows_of_a_code_how_long_it_is_and_nothing_else() -> TestResult {
    let mut drawn = Drawn::new(1);
    for length in 4..=12 {
        let shown = format!("{:?}", LockCode::parse(&"0".repeat(length))?);
        for number in 0..10_000 {
            let typed = if length == 4 {
                format!("{number:04}")
            } else {
                drawn.digits(length)
            };
            assert_eq!(format!("{:?}", LockCode::parse(&typed)?), shown, "{typed}");
        }
    }
    Ok(())
}

/// Whether whoever types `typed` has the code `right`.
fn is_right(typed: &str, right: &str) -> Result<bool, CodeError> {
    let mut credential = CodeCredential::enroll(&LockCode::parse(right)?);
    Ok(credential.verify(&LockCode::parse(typed)?) == CodeVerdict::Accepted)
}

/// All codes of four digits are typed for drawn ones of four, and drawn ones of any
/// length for each other.
#[test]
fn only_the_right_code_is_right() -> TestResult {
    let mut drawn = Drawn::new(2);
    for _ in 0..50 {
        let right = drawn.digits(4);
        for number in 0..10_000 {
            let typed = format!("{number:04}");
            let is_it = typed == right;
            assert_eq!(is_right(&typed, &right)?, is_it, "{typed} for {right}");
        }
    }
    for _ in 0..100_000 {
        let length = 4 + usize::try_from(drawn.below(9))?;
        let right = drawn.digits(length);
        // Another digit at one place, one digit more or less, and any other one.
        let mut near = right.clone().into_bytes();
        let place = usize::try_from(drawn.below(u64::try_from(length)?))?;
        near[place] = b'0' + (near[place] - b'0' + 1 + u8::try_from(drawn.below(9))?) % 10;
        let longer = format!("{right}{}", drawn.below(10));
        let far = drawn.digits(length);
        assert!(is_right(&right, &right)?, "{right}");
        for typed in [String::from_utf8(near)?, longer, far] {
            if typed.len() <= 12 {
                let is_it = typed == right;
                assert_eq!(is_right(&typed, &right)?, is_it, "{typed} for {right}");
            }
        }
    }
    // These two have the same digest (FNV-1a, 64 bits).
    assert!(!is_right("366553499901", "732637181125")?);
    Ok(())
}

/// What can happen to a [`CodeCredential`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Right,
    Wrong,
    Reset,
}

/// Whatever happens in up to eight steps, and with each number of wrong ones up
/// to four: 49,205 courses.
#[test]
fn after_too_many_wrong_codes_in_a_row_none_is_right_until_the_reset() -> TestResult {
    let [right, wrong] = [LockCode::parse("4711")?, LockCode::parse("0815")?];
    let mut courses = 0;
    for most in 0..=4 {
        let new = CodeCredential::enroll_with_limit(&right, most);
        let mut open = vec![(new, 0_u32, 0)];
        while let Some((before, wrong_in_a_row, steps)) = open.pop() {
            courses += 1;
            let is_too_many = wrong_in_a_row >= most;
            assert_eq!(before.is_locked_out(), is_too_many);
            assert_eq!(before.failure_count(), wrong_in_a_row.min(most));
            if steps == 8 {
                continue;
            }
            for step in [Step::Right, Step::Wrong, Step::Reset] {
                let mut after = before.clone();
                let in_a_row = match step {
                    Step::Right if is_too_many => {
                        assert_eq!(after.verify(&right), CodeVerdict::LockedOut);
                        wrong_in_a_row
                    }
                    Step::Right => {
                        assert_eq!(after.verify(&right), CodeVerdict::Accepted);
                        0
                    }
                    Step::Wrong => {
                        let last = wrong_in_a_row + 1 >= most;
                        let said = after.verify(&wrong);
                        assert_eq!(said == CodeVerdict::LockedOut, last);
                        assert_ne!(said, CodeVerdict::Accepted);
                        wrong_in_a_row + 1
                    }
                    Step::Reset => {
                        after.reset();
                        0
                    }
                };
                open.push((after, in_a_row, steps + 1));
            }
        }
    }
    assert_eq!(courses, 5 * (3_usize.pow(9) - 1) / 2);
    Ok(())
}

/// A door that takes five wrong codes, as those of a home do.
#[test]
fn a_household_may_be_wrong_four_times_in_a_row() -> TestResult {
    let [right, wrong] = [LockCode::parse("4711")?, LockCode::parse("0815")?];
    let mut credential = CodeCredential::enroll(&right);
    for _ in 0..4 {
        assert_eq!(credential.verify(&wrong), CodeVerdict::Rejected);
    }
    let mut another = credential.clone();
    assert_eq!(credential.verify(&right), CodeVerdict::Accepted);
    assert_eq!(credential.failure_count(), 0);
    assert_eq!(another.verify(&wrong), CodeVerdict::LockedOut);
    assert_eq!(another.verify(&right), CodeVerdict::LockedOut);
    Ok(())
}

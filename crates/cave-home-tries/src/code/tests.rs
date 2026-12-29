// SPDX-License-Identifier: Apache-2.0
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn rejects_empty_and_short() {
    assert_eq!(LockCode::parse(""), Err(CodeError::Empty));
    assert_eq!(LockCode::parse("12"), Err(CodeError::TooShort));
    assert_eq!(LockCode::parse("123"), Err(CodeError::TooShort));
}

#[test]
fn accepts_minimum_length() -> TestResult {
    let c = LockCode::parse("1234")?;
    assert_eq!(c.len(), 4);
    Ok(())
}

#[test]
fn rejects_too_long() {
    let long = "1234567890123"; // 13 digits
    assert_eq!(LockCode::parse(long), Err(CodeError::TooLong));
}

#[test]
fn accepts_maximum_length() {
    let max = "123456789012"; // 12 digits
    assert!(LockCode::parse(max).is_ok());
}

#[test]
fn rejects_non_digits() {
    assert_eq!(LockCode::parse("12a4"), Err(CodeError::NotDigits));
    assert_eq!(LockCode::parse("12 4"), Err(CodeError::NotDigits));
    assert_eq!(LockCode::parse("12#4"), Err(CodeError::NotDigits));
}

#[test]
fn debug_never_reveals_digits() -> TestResult {
    let c = LockCode::parse("4242")?;
    let rendered = format!("{c:?}");
    assert!(
        !rendered.contains("4242"),
        "PIN leaked into Debug: {rendered}"
    );
    assert!(rendered.contains("len"));
    Ok(())
}

#[test]
fn matching_codes_are_equal() -> TestResult {
    let a = LockCode::parse("9182")?;
    let b = LockCode::parse("9182")?;
    assert!(a.ct_eq(&b));
    Ok(())
}

#[test]
fn different_codes_differ() -> TestResult {
    let a = LockCode::parse("9182")?;
    let b = LockCode::parse("9183")?;
    assert!(!a.ct_eq(&b));
    Ok(())
}

#[test]
fn the_order_of_the_digits_counts() -> TestResult {
    let a = LockCode::parse("1234")?;
    let b = LockCode::parse("4321")?;
    assert!(!a.ct_eq(&b), "digit order must matter");
    Ok(())
}

#[test]
fn wrong_codes_are_counted_up_to_the_largest_number_and_no_further() -> TestResult {
    let most = u32::MAX;
    let mut credential = CodeCredential::enroll_with_limit(&LockCode::parse("4711")?, most);
    credential.failures = most - 1;
    let wrong = LockCode::parse("0815")?;
    for _ in 0..3 {
        assert_eq!(credential.verify(&wrong), CodeVerdict::LockedOut);
        assert_eq!(credential.failure_count(), most);
    }
    Ok(())
}

#[test]
fn correct_pin_accepted() -> TestResult {
    let stored = LockCode::parse("2468")?;
    let mut cred = CodeCredential::enroll(&stored);
    let attempt = LockCode::parse("2468")?;
    assert_eq!(cred.verify(&attempt), CodeVerdict::Accepted);
    Ok(())
}

#[test]
fn wrong_pin_rejected() -> TestResult {
    let stored = LockCode::parse("2468")?;
    let mut cred = CodeCredential::enroll(&stored);
    let attempt = LockCode::parse("0000")?;
    assert_eq!(cred.verify(&attempt), CodeVerdict::Rejected);
    assert_eq!(cred.failure_count(), 1);
    Ok(())
}

#[test]
fn correct_pin_resets_failures() -> TestResult {
    let stored = LockCode::parse("2468")?;
    let mut cred = CodeCredential::enroll(&stored);
    let wrong = LockCode::parse("0000")?;
    let right = LockCode::parse("2468")?;
    assert_eq!(cred.verify(&wrong), CodeVerdict::Rejected);
    assert_eq!(cred.verify(&wrong), CodeVerdict::Rejected);
    assert_eq!(cred.failure_count(), 2);
    assert_eq!(cred.verify(&right), CodeVerdict::Accepted);
    assert_eq!(cred.failure_count(), 0);
    Ok(())
}

#[test]
fn locks_out_after_threshold() -> TestResult {
    let stored = LockCode::parse("2468")?;
    let mut cred = CodeCredential::enroll_with_limit(&stored, 3);
    let wrong = LockCode::parse("0000")?;
    assert_eq!(cred.verify(&wrong), CodeVerdict::Rejected);
    assert_eq!(cred.verify(&wrong), CodeVerdict::Rejected);
    // Third failure crosses the threshold.
    assert_eq!(cred.verify(&wrong), CodeVerdict::LockedOut);
    assert!(cred.is_locked_out());
    Ok(())
}

#[test]
fn locked_out_refuses_even_correct_pin() -> TestResult {
    let stored = LockCode::parse("2468")?;
    let mut cred = CodeCredential::enroll_with_limit(&stored, 2);
    let wrong = LockCode::parse("0000")?;
    let right = LockCode::parse("2468")?;
    cred.verify(&wrong);
    cred.verify(&wrong); // now locked out
    assert_eq!(
        cred.verify(&right),
        CodeVerdict::LockedOut,
        "a brute-force lock-out must not be bypassed by guessing right after"
    );
    Ok(())
}

#[test]
fn reset_clears_lockout() -> TestResult {
    let stored = LockCode::parse("2468")?;
    let mut cred = CodeCredential::enroll_with_limit(&stored, 1);
    let wrong = LockCode::parse("0000")?;
    let right = LockCode::parse("2468")?;
    cred.verify(&wrong); // locked out
    assert!(cred.is_locked_out());
    cred.reset();
    assert!(!cred.is_locked_out());
    assert_eq!(cred.verify(&right), CodeVerdict::Accepted);
    Ok(())
}

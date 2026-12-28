// SPDX-License-Identifier: Apache-2.0
//! The code of a household, and how often somebody may be wrong about it.
//!
//! A [`LockCode`] is what somebody types at a door. Of the right one only a
//! [`CodeDigest`] is kept. [`CodeCredential`] compares the two, and counts the
//! wrong ones.
//!
//! The digest is **no** cryptographic hash. It is for comparing codes in the
//! memory of a home that runs, and for nothing that is written into a file. A
//! hash for that (Argon2id or scrypt, with a salt) is missing: ADR-016, and
//! `[[unmapped]]` in the `parity.manifest.toml` of cave-home-lock.

use alloc::vec::Vec;

/// Minimum PIN length we accept. Four digits is the residential keypad floor.
pub const MIN_CODE_LEN: usize = 4;

/// Maximum PIN length we accept. Generous upper bound to fit any vendor keypad
/// while still rejecting unbounded input.
pub const MAX_CODE_LEN: usize = 12;

/// Why a [`LockCode`] could not be constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeError {
    /// The PIN was empty.
    Empty,
    /// The PIN was shorter than [`MIN_CODE_LEN`].
    TooShort,
    /// The PIN was longer than [`MAX_CODE_LEN`].
    TooLong,
    /// The PIN contained a character that is not a keypad digit `0`–`9`.
    NotDigits,
}

impl core::fmt::Display for CodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Empty => f.write_str("code is empty"),
            Self::TooShort => f.write_str("code is too short"),
            Self::TooLong => f.write_str("code is too long"),
            Self::NotDigits => f.write_str("code contains a non-digit character"),
        }
    }
}

impl core::error::Error for CodeError {}

/// A validated keypad PIN.
///
/// Construction enforces the length and digit-only invariants up front, so the
/// rest of the system never has to defend against an empty or malformed PIN.
/// The PIN is held only long enough to digest it for storage or to verify a
/// presented attempt; it is never exposed back out as a string.
#[derive(Clone, PartialEq, Eq)]
pub struct LockCode {
    digits: Vec<u8>,
}

impl core::fmt::Debug for LockCode {
    /// A log shows of a code how long it is, and nothing else.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LockCode")
            .field("len", &self.digits.len())
            .finish_non_exhaustive()
    }
}

impl LockCode {
    /// Four to twelve digits are a code, and nothing else is one.
    ///
    /// # Errors
    /// Returns [`CodeError`] if the PIN is empty, outside
    /// [`MIN_CODE_LEN`]..=[`MAX_CODE_LEN`], or contains a non-digit character.
    pub fn parse(raw: &str) -> Result<Self, CodeError> {
        if raw.is_empty() {
            return Err(CodeError::Empty);
        }
        if raw.len() < MIN_CODE_LEN {
            return Err(CodeError::TooShort);
        }
        if raw.len() > MAX_CODE_LEN {
            return Err(CodeError::TooLong);
        }
        let mut digits = Vec::with_capacity(raw.len());
        for b in raw.bytes() {
            if !b.is_ascii_digit() {
                return Err(CodeError::NotDigits);
            }
            digits.push(b);
        }
        Ok(Self { digits })
    }

    /// The number of digits in the PIN. Length is not secret.
    #[must_use]
    pub fn len(&self) -> usize {
        self.digits.len()
    }

    /// Whether the PIN has no digits. Always `false` for a constructed
    /// [`LockCode`] (kept for API completeness / clippy's `is_empty` lint).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.digits.is_empty()
    }

    /// The same digits have the same digest, and no two codes of up to six digits
    /// share one.
    ///
    /// For longer codes that is not claimed: there are too many to compare each
    /// with each, and the tests draw some.
    #[must_use]
    pub fn digest(&self) -> CodeDigest {
        CodeDigest::of(&self.digits)
    }
}

/// What is kept of a code to compare another one with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeDigest([u8; 8]);

impl CodeDigest {
    /// Fold bytes into eight. Their order counts, and how many there are.
    fn of(bytes: &[u8]) -> Self {
        // FNV-1a, 64 bits. Its products are meant to wrap around.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // Mix the length in so "12" and "1212..." cannot trivially align.
        hash ^= bytes.len() as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        Self(hash.to_le_bytes())
    }

    /// Two digests are the same only if all their bytes are, and each byte is
    /// looked at, wherever the first difference is.
    ///
    /// So how long a wrong code takes says nothing about how wrong it was.
    #[must_use]
    pub fn ct_eq(&self, other: &Self) -> bool {
        let mut diff: u8 = 0;
        for i in 0..self.0.len() {
            diff |= self.0[i] ^ other.0[i];
        }
        diff == 0
    }
}

/// The outcome of presenting a PIN to a lock that has a stored credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeVerdict {
    /// The presented PIN matched the stored credential.
    Accepted,
    /// The presented PIN did not match.
    Rejected,
    /// The lock is in a temporary lock-out after too many wrong attempts; no
    /// PIN is accepted until the lock-out clears.
    LockedOut,
}

/// Stored keypad credential plus failed-attempt accounting.
///
/// This is the safety logic around a PIN: it never holds the plaintext (only
/// the digest), it counts consecutive failures, and it refuses further attempts
/// once a threshold is crossed — the classic keypad lock-out that stops a
/// brute-force walk of every 4-digit PIN.
#[derive(Debug, Clone)]
pub struct CodeCredential {
    expected: CodeDigest,
    failures: u32,
    max_failures: u32,
}

impl CodeCredential {
    /// Number of consecutive wrong PINs allowed before lock-out, by default.
    pub const DEFAULT_MAX_FAILURES: u32 = 5;

    /// Nobody has been wrong yet, and the fifth wrong code in a row is one too
    /// many.
    #[must_use]
    pub fn enroll(code: &LockCode) -> Self {
        Self::enroll_with_limit(code, Self::DEFAULT_MAX_FAILURES)
    }

    /// The same with another number than five. With 0 no code is ever right.
    #[must_use]
    pub fn enroll_with_limit(code: &LockCode, max_failures: u32) -> Self {
        Self {
            expected: code.digest(),
            failures: 0,
            max_failures,
        }
    }

    /// Whether no code is right until [`Self::reset`].
    #[must_use]
    pub const fn is_locked_out(&self) -> bool {
        self.failures >= self.max_failures
    }

    /// How many wrong codes there have been since the last right one or the last
    /// reset. Those that come when there were too many already do not count.
    #[must_use]
    pub const fn failure_count(&self) -> u32 {
        self.failures
    }

    /// After too many wrong codes in a row none is right until [`Self::reset`],
    /// the right one included.
    ///
    /// The one that is too many says [`CodeVerdict::LockedOut`] already. A right
    /// one before it makes the count begin anew.
    pub fn verify(&mut self, presented: &LockCode) -> CodeVerdict {
        if self.is_locked_out() {
            return CodeVerdict::LockedOut;
        }
        if presented.digest().ct_eq(&self.expected) {
            self.failures = 0;
            CodeVerdict::Accepted
        } else {
            self.failures = self.failures.saturating_add(1);
            if self.is_locked_out() {
                CodeVerdict::LockedOut
            } else {
                CodeVerdict::Rejected
            }
        }
    }

    /// From here on nobody has been wrong.
    pub const fn reset(&mut self) {
        self.failures = 0;
    }
}

#[cfg(test)]
mod tests {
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
        assert!(!c.is_empty());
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
    fn matching_codes_digest_equal() -> TestResult {
        let a = LockCode::parse("9182")?.digest();
        let b = LockCode::parse("9182")?.digest();
        assert!(a.ct_eq(&b));
        Ok(())
    }

    #[test]
    fn different_codes_digest_differ() -> TestResult {
        let a = LockCode::parse("9182")?.digest();
        let b = LockCode::parse("9183")?.digest();
        assert!(!a.ct_eq(&b));
        Ok(())
    }

    #[test]
    fn order_sensitive_digest() -> TestResult {
        let a = LockCode::parse("1234")?.digest();
        let b = LockCode::parse("4321")?.digest();
        assert!(!a.ct_eq(&b), "digit order must matter");
        Ok(())
    }

    /// All 1,110,000 of them.
    #[test]
    fn no_two_codes_of_up_to_six_digits_share_a_digest() {
        let mut digests = Vec::new();
        for length in 4..=6 {
            let all = (0..length).fold(1_u32, |all, _| all * 10);
            for number in 0..all {
                let mut code = [b'0'; 6];
                let mut left = number;
                for digit in &mut code[..length] {
                    *digit += u8::try_from(left % 10).unwrap_or(0);
                    left /= 10;
                }
                digests.push(CodeDigest::of(&code[..length]).0);
            }
        }
        assert_eq!(digests.len(), 1_110_000);
        digests.sort_unstable();
        digests.dedup();
        assert_eq!(digests.len(), 1_110_000);
    }

    /// Whichever byte it is, and however it differs.
    #[test]
    fn one_other_byte_makes_another_digest() {
        for bytes in [[0; 8], [0xff; 8], [1, 2, 3, 4, 5, 6, 7, 8]] {
            assert!(CodeDigest(bytes).ct_eq(&CodeDigest(bytes)));
            for place in 0..8 {
                for difference in 1..=0xff {
                    let mut other = bytes;
                    other[place] ^= difference;
                    assert!(!CodeDigest(bytes).ct_eq(&CodeDigest(other)));
                }
            }
        }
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
}

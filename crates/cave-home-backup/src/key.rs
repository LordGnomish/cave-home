// SPDX-License-Identifier: Apache-2.0
//! The key of the copies.
//!
//! It has two halves (X25519, the native keys of the `age` format). The hub
//! keeps the one that locks, which opens nothing. The other one, which opens,
//! is shown once and written down on paper: whoever finds the stick, or reads
//! the disk of the hub years later, cannot open a copy with either.

use crate::BackupError;
use age::secrecy::ExposeSecret;
use age::x25519::{self, Identity};
use std::fmt;
use std::str::FromStr;

/// How a key begins.
const BEGIN: &str = "AGE-SECRET-KEY-1";

/// The key that opens copies. It is in no file, no message and no `Debug`
/// output of this crate.
#[derive(Clone)]
pub struct RecoveryKey(Identity);

impl RecoveryKey {
    /// A new one, from the random numbers of the operating system.
    #[must_use]
    #[expect(deprecated, reason = "another kind of key is the next step of ADR-039")]
    pub fn make() -> Self {
        Self(Identity::generate())
    }

    /// It for a piece of paper, in groups of four characters.
    #[must_use]
    pub fn to_write_down(&self) -> String {
        let key = self.for_the_age_tool();
        let mut paper = BEGIN.to_owned();
        for (at, letter) in key.trim_start_matches(BEGIN).chars().enumerate() {
            if at % 4 == 0 {
                paper.push(' ');
            }
            paper.push(letter);
        }
        paper
    }

    /// It in one piece, as the `age` tool reads it from a file.
    #[must_use]
    pub fn for_the_age_tool(&self) -> String {
        self.0.to_string().expose_secret().to_owned()
    }

    pub(crate) fn lock(&self) -> Lock {
        Lock(self.0.to_public())
    }

    pub(crate) const fn identity(&self) -> &Identity {
        &self.0
    }
}

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey(…)")
    }
}

/// Blanks, line ends and small letters do not matter.
impl FromStr for RecoveryKey {
    type Err = BackupError;

    fn from_str(typed: &str) -> Result<Self, BackupError> {
        let key: String = typed.split_whitespace().collect();
        let key = key.to_uppercase().parse();
        key.map(Self).map_err(|_: &str| BackupError::Mistyped)
    }
}

/// The half of a key that the hub keeps, and that only locks.
#[derive(Clone)]
#[expect(deprecated, reason = "see `RecoveryKey::make`")]
pub struct Lock(pub x25519::Recipient);

impl fmt::Display for Lock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for Lock {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

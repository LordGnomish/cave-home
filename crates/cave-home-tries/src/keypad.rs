// SPDX-License-Identifier: Apache-2.0
//! A keypad that takes no code for a while after too many wrong ones.

use crate::code::{CodeCredential, CodeVerdict, LockCode};
use core::time::Duration;

/// What becomes of what somebody has typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "only `Right` lets somebody in"]
pub enum Checked {
    /// It is the code.
    Right,
    /// It is another one, or none at all.
    Wrong,
    /// Nobody has typed anything.
    Missing,
    /// No code is taken at the moment, whatever it is.
    Closed {
        /// How long that still lasts.
        left: Duration,
    },
}

/// A code, and how often somebody has just been wrong about it.
///
/// Whoever asks says when that is: as the time since a moment that stays the
/// same for this keypad.
#[derive(Clone)]
pub struct Keypad {
    credential: CodeCredential,
    /// How long no code is taken after too many wrong ones.
    pause: Duration,
    /// Since when none is taken.
    closed: Option<Duration>,
}

impl Keypad {
    /// Nobody has typed anything yet. How many wrong codes in a row are too
    /// many is up to `credential`, and how long none is taken after them is
    /// `pause`.
    #[must_use]
    pub const fn new(credential: CodeCredential, pause: Duration) -> Self {
        Self {
            credential,
            pause,
            closed: None,
        }
    }

    /// After too many wrong codes in a row no code is right for the whole pause,
    /// the right one included.
    ///
    /// With the numbers of a door: after five wrong codes in a row nobody gets in
    /// with a code for five minutes. And also:
    ///
    /// - In any time shorter than the pause no more wrong codes are compared than
    ///   that, unless a right one came in between.
    /// - What is no code of 4 to 12 digits is no try, and changes nothing.
    /// - When the pause is over the right code is right, whatever was typed
    ///   meanwhile, unless no code ever is
    ///   ([`CodeCredential::enroll_with_limit`] with 0).
    pub fn check(&mut self, typed: Option<&str>, now: Duration) -> Checked {
        if let Some(since) = self.closed {
            let left = self.pause.saturating_sub(now.saturating_sub(since));
            if !left.is_zero() {
                return Checked::Closed { left };
            }
            self.closed = None;
            self.credential.reset();
        }
        let Some(typed) = typed else {
            return Checked::Missing;
        };
        // One that is no code at all is none that somebody tries.
        let Ok(code) = LockCode::parse(typed) else {
            return Checked::Wrong;
        };
        match self.credential.verify(&code) {
            CodeVerdict::Accepted => Checked::Right,
            CodeVerdict::Rejected => Checked::Wrong,
            CodeVerdict::LockedOut => {
                self.closed = Some(now);
                Checked::Closed { left: self.pause }
            }
        }
    }
}

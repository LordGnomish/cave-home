// SPDX-License-Identifier: Apache-2.0
//! How many codes a lock takes that does not say whether one was wrong.
//!
//! Many a lock does not say it: it stays as it is. So every code counts as one
//! that did not work until the lock has moved. After some of them it takes one
//! now and then, whoever types it.

use core::time::Duration;

/// How many codes a lock takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockRule {
    /// So many one after the other before it has moved.
    pub in_a_row: u32,
    /// After those it takes one in this time.
    pub pause: Duration,
    /// After this long without a code the ones before are forgotten. It is not
    /// shorter than `in_a_row` pauses, or to wait for it would be faster.
    pub count_for: Duration,
}

/// The codes that one lock has had.
///
/// Whoever asks says when that is: as the time since a moment that stays the
/// same for this lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodesInARow {
    /// How many have not worked.
    codes: u32,
    /// When the last one came.
    last: Duration,
}

impl CodesInARow {
    /// A lock that has had none, at `now`.
    #[must_use]
    pub const fn new(now: Duration) -> Self {
        Self {
            codes: 0,
            last: now,
        }
    }

    /// While a lock does not move it takes so many codes in a row, and after them
    /// no more than one in each pause.
    ///
    /// With the numbers of the page: five, and then one a minute, so not more than
    /// 65 in an hour. And also:
    ///
    /// - A lock that has moved since the last code, or that has had none for long
    ///   enough, takes as many in a row again. `has_moved` says the first.
    /// - A code that is not taken changes nothing: whoever goes on sending them
    ///   makes nobody wait longer.
    ///
    /// The one that is taken counts already. So whoever sends many at the same
    /// moment has sent as many.
    #[must_use]
    pub fn takes_one(&mut self, now: Duration, has_moved: bool, rule: &LockRule) -> bool {
        let since = now.saturating_sub(self.last);
        let is_new = has_moved || since >= rule.count_for;
        let codes = if is_new { 0 } else { self.codes };
        let takes_one = codes < rule.in_a_row || since >= rule.pause;
        if takes_one {
            self.codes = codes.saturating_add(1);
            self.last = now;
        }
        takes_one
    }

    /// Whether the next code has to wait for the pause, if the lock does not move.
    #[must_use]
    pub const fn has_had_enough(&self, rule: &LockRule) -> bool {
        self.codes >= rule.in_a_row
    }
}

#[cfg(test)]
mod tests {
    use super::{CodesInARow, LockRule};
    use core::time::Duration;

    #[test]
    fn after_more_codes_than_can_be_counted_the_next_one_still_has_to_wait() {
        let minute = Duration::from_secs(60);
        let rule = LockRule {
            in_a_row: 5,
            pause: minute,
            count_for: minute * 15,
        };
        let mut codes = CodesInARow {
            codes: u32::MAX,
            last: Duration::ZERO,
        };
        assert!(codes.takes_one(minute, false, &rule));
        assert!(codes.has_had_enough(&rule));
        assert!(!codes.takes_one(minute, false, &rule));
    }
}

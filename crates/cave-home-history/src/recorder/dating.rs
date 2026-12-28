// SPDX-License-Identifier: Apache-2.0
//! When something happened, on a computer of which the clock may be wrong.
//!
//! A small computer without a battery starts in 1970, or at the time at which
//! it was last switched off, and learns the time from the internet a little
//! later, or much later. What happens until then goes on from the last thing
//! that is known to have happened, and is put right when the clock is.

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// 1 December 2026: this program is not older.
const EARLIEST: i64 = 1_796_083_200_000;

/// How far a clock may be behind the last thing that happened: it is
/// corrected a little now and then.
const BEHIND: i64 = 5 * MINUTE;

/// A clock that is further ahead of the last thing that happened may be
/// wrong: nothing is removed because of its age on the first day.
const AHEAD: i64 = DAY;
/// And one that is so far ahead is not believed in that at all.
const FAR_AHEAD: i64 = 400 * DAY;

/// Gives times. `steady` is always a clock that nobody sets, and `wall` the
/// one of the computer, both in milliseconds.
#[derive(Debug, Clone)]
pub struct Dating {
    /// The time is `steady` and this.
    offset: i64,
    /// `wall` was `steady` and this when somebody looked last.
    wall: i64,
    /// Whether the clock of the computer is not believed.
    is_estimate: bool,
    /// `steady` at the start, or when the clock was set since.
    start: i64,
    /// How far the clock was ahead at the start, or when it was set forward
    /// since.
    ahead: i64,
}

impl Dating {
    /// `newest` is the time of the last thing that happened, 0 if there is
    /// none.
    pub fn new(newest: i64, wall: i64, steady: i64) -> Self {
        let is_estimate = wall < EARLIEST || wall < newest - BEHIND;
        let time = if is_estimate {
            newest.max(EARLIEST) + 1_000
        } else {
            wall
        };
        Self {
            offset: time - steady,
            wall: wall - steady,
            is_estimate,
            start: steady,
            ahead: if newest == 0 { 0 } else { time - newest },
        }
    }

    /// Look at the clock of the computer again. When it is right and was not
    /// before, returns by how much everything since the start was later than
    /// it was said to be.
    pub const fn look(&mut self, wall: i64, steady: i64) -> Option<i64> {
        let offset = wall - steady;
        let was_set = (offset - self.wall).abs() > MINUTE;
        self.wall = offset;
        if wall < EARLIEST {
            return None;
        }
        // One that nobody sets for so long is right after all, and what is
        // there is from a time when it was wrong.
        let is_believed = !self.is_estimate || steady - self.start > HOUR;
        if !was_set && !is_believed {
            return None;
        }
        let by = offset - self.offset;
        (self.offset, self.is_estimate) = (offset, false);
        // What is less than a minute does not matter, and is no mistake.
        if by.abs() <= MINUTE {
            return None;
        }
        // One that jumps forward may be wrong, as at the start.
        (self.ahead, self.start) = (if by > 0 { by } else { 0 }, steady);
        Some(by)
    }

    /// The time at `steady`.
    pub const fn date(&self, steady: i64) -> i64 {
        steady + self.offset
    }

    /// Whether the time is sure enough to remove what is old.
    pub const fn may_expire(&self, steady: i64) -> bool {
        let is_sure = self.ahead <= AHEAD || steady - self.start >= DAY;
        !self.is_estimate && is_sure && self.ahead <= FAR_AHEAD
    }
}

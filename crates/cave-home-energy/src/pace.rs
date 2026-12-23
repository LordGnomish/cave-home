// SPDX-License-Identifier: Apache-2.0
//! How long an adapter waits for what.

use std::time::Duration;

/// How long an adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// For the answer to one question.
    pub answer: Duration,
    /// From one look at the device to the next.
    pub poll: Duration,
    /// Before the second try to reach a device. Each pause is twice as long as
    /// the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(5),
            poll: Duration::from_secs(10),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
        }
    }
}

/// The pauses between the tries to reach a device that does not answer.
#[derive(Debug, Clone, Copy)]
pub struct Pauses {
    pace: Pace,
    next: Duration,
}

impl Pauses {
    #[must_use]
    pub const fn new(pace: Pace) -> Self {
        Self {
            pace,
            next: pace.first_pause,
        }
    }

    /// How long to wait before the next try. The one after that waits longer.
    pub fn grow(&mut self) -> Duration {
        let pause = self.next.min(self.pace.longest_pause);
        self.next = pause * 2;
        pause
    }

    /// The device has answered: the next pause is short again.
    pub const fn reset(&mut self) {
        self.next = self.pace.first_pause;
    }
}

#[cfg(test)]
mod tests {
    use super::{Pace, Pauses};

    #[test]
    fn a_pause_is_twice_as_long_as_the_one_before_and_never_too_long() {
        let mut pauses = Pauses::new(Pace::default());
        let mut seconds = || pauses.grow().as_secs();
        let first: Vec<u64> = (0..8).map(|_| seconds()).collect();
        assert_eq!(first, [1, 2, 4, 8, 16, 32, 60, 60]);
        pauses.reset();
        assert_eq!(pauses.grow().as_secs(), 1);
    }
}

// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! Pauses that get longer, before something is tried once more.
//!
//! There is no chance in them. Whoever uses them begins anew when something has
//! worked, so that a connection that is lost now and then is not waited for as
//! long as one that is gone.

use core::time::Duration;

/// Pauses that get longer, up to a longest one.
#[derive(Debug, Clone)]
pub struct Backoff {
    base: Duration,
    max: Duration,
    attempt: u32,
}

impl Backoff {
    /// The first pause is `base`, and no pause is longer than `max`.
    #[must_use]
    pub const fn new(base: Duration, max: Duration) -> Self {
        Self {
            base,
            max,
            attempt: 0,
        }
    }

    /// Each pause is twice as long as the one before, and none is longer than the
    /// longest.
    ///
    /// This is the next one, in whole milliseconds. If the first one is less than
    /// a millisecond, there are none.
    pub fn next_delay(&mut self) -> Duration {
        let factor = 1u64.checked_shl(self.attempt).unwrap_or(u64::MAX);
        let base_ms = u64::try_from(self.base.as_millis()).unwrap_or(u64::MAX);
        let delay_ms = base_ms.saturating_mul(factor);
        let capped = delay_ms.min(u64::try_from(self.max.as_millis()).unwrap_or(u64::MAX));
        self.attempt = self.attempt.saturating_add(1);
        Duration::from_millis(capped)
    }

    /// The next pause is the first one again.
    pub const fn reset(&mut self) {
        self.attempt = 0;
    }

    /// How many pauses there have been since the last reset.
    #[must_use]
    pub const fn attempt(&self) -> u32 {
        self.attempt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn first_delay_is_base() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        assert_eq!(b.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn delay_doubles_each_attempt() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        assert_eq!(b.next_delay(), Duration::from_secs(1));
        assert_eq!(b.next_delay(), Duration::from_secs(2));
        assert_eq!(b.next_delay(), Duration::from_secs(4));
    }

    #[test]
    fn caps_at_max() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(5));
        for _ in 0..10 {
            assert!(b.next_delay() <= Duration::from_secs(5));
        }
        assert_eq!(b.next_delay(), Duration::from_secs(5));
    }

    #[test]
    fn reset_returns_to_base() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        b.next_delay();
        b.next_delay();
        b.reset();
        assert_eq!(b.attempt(), 0);
        assert_eq!(b.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn after_more_pauses_than_can_be_counted_it_is_still_the_longest() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        b.attempt = u32::MAX - 1;
        for _ in 0..3 {
            assert_eq!(b.next_delay(), Duration::from_secs(60));
            assert_eq!(b.attempt(), u32::MAX);
        }
    }

    #[test]
    fn attempt_counts_up() {
        let mut b = Backoff::new(Duration::from_millis(100), Duration::from_secs(1));
        assert_eq!(b.attempt(), 0);
        b.next_delay();
        assert_eq!(b.attempt(), 1);
    }
}

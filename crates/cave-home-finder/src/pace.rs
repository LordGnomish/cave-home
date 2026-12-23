// SPDX-License-Identifier: Apache-2.0
//! When to ask the network the next time: soon at first, then less and less.

use fastrand::Rng;
use std::time::{Duration, Instant};

/// A moment of chance before the first question, so that hubs that get their
/// power back together do not ask together (RFC 6762, 5.2).
const CHANCE: std::ops::RangeInclusive<u64> = 20..=120;

/// A row of rounds. Each pause is twice as long as the one before, and a
/// little chance, up to a longest one.
#[derive(Debug, Clone)]
pub struct Pace {
    next: Instant,
    pause: Duration,
    first: Duration,
    longest: Duration,
}

impl Pace {
    /// Begins at `now`, with `first` as the first pause.
    pub fn new(first: Duration, longest: Duration, now: Instant, random: &mut Rng) -> Self {
        Self {
            next: now + Duration::from_millis(random.u64(CHANCE)),
            pause: first,
            first,
            longest,
        }
    }

    /// Begin again, with short pauses. A round that comes sooner anyway is not
    /// put off.
    pub fn restart(&mut self, now: Instant, random: &mut Rng) {
        let next = self.next;
        *self = Self::new(self.first, self.longest, now, random);
        self.next = self.next.min(next);
    }

    pub const fn next(&self) -> Instant {
        self.next
    }

    /// Whether it is time for a round. If so, the next one is set.
    pub fn is_due(&mut self, now: Instant, random: &mut Rng) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + self.pause.mul_f64(random.f64().mul_add(0.02, 1.0));
        self.pause = (self.pause * 2).min(self.longest);
        true
    }

    /// Before a round: half of the pause that ends with it, a second at least: how long the
    /// question of somebody else is as good as an own one.
    pub fn window(&self) -> Duration {
        (self.pause / 4).max(Duration::from_secs(1))
    }
}

// SPDX-License-Identifier: Apache-2.0
//! How fast codes can be tried.
//!
//! The rule is the one that the page of the home has for passwords: nobody is
//! ever refused for having been wrong too often, because one person could keep
//! the others out like this. After five wrong codes there is a pause before the
//! next one is looked at, one second at first and ten at most. Codes wait for each
//! other in the order in which they come, and the right one is right at the end
//! of it.
//!
//! An alarm does not know who types. So it has one queue for everybody.

use cave_home_hub::Clock;
use cave_home_tries::pause_after;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;

/// So many wrong ones have no consequence.
const FREE: u32 = 5;

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(10);

/// How long a wrong one counts.
const COUNTS_FOR: Duration = Duration::from_secs(15 * 60);

/// How many can wait.
const WAITING: usize = 4;

#[derive(Default)]
struct Past {
    wrong: u32,
    /// How long the home had been running at the last one.
    last: Duration,
}

/// What has become of a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tried {
    Right,
    Wrong,
    /// Too many others wait. Nobody has looked at it.
    NotNow,
}

/// The codes that are tried at one alarm.
#[derive(Default)]
pub struct Tries {
    waiting: AtomicUsize,
    /// The wrong ones in `past`, for the file.
    wrong: AtomicU32,
    past: Mutex<Past>,
}

/// A place in the queue, which is free again when this is dropped.
struct Place<'t>(&'t AtomicUsize);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Tries {
    /// After so many `wrong` ones before the start, for a home that has been running
    /// for `now`.
    pub fn after(wrong: u32, now: Duration) -> Self {
        let past = Past { wrong, last: now };
        Self {
            waiting: AtomicUsize::default(),
            wrong: AtomicU32::new(wrong),
            past: Mutex::new(past),
        }
    }

    pub fn wrong(&self) -> u32 {
        self.wrong.load(Ordering::SeqCst)
    }

    /// Look at a code when it has its turn, and return whether it `is_right`.
    /// Whoever does not wait for that has not tried.
    pub async fn look_at(&self, clock: &Clock, is_right: impl FnOnce() -> bool + Send) -> Tried {
        let place = Place(&self.waiting);
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= WAITING {
            return Tried::NotNow;
        }
        let mut past = self.past.lock().await;
        if clock.running().saturating_sub(past.last) >= COUNTS_FOR {
            past.wrong = 0;
        }
        if let Some(pauses) = past.wrong.checked_sub(FREE) {
            let pause = pause_after(pauses, FIRST_PAUSE, LONGEST_PAUSE);
            let next = past.last.saturating_add(pause);
            clock.sleep(next.saturating_sub(clock.running())).await;
        }
        let is_right = is_right();
        if is_right {
            *past = Past::default();
        } else {
            past.wrong = past.wrong.saturating_add(1);
            past.last = clock.running();
        }
        self.wrong.store(past.wrong, Ordering::SeqCst);
        drop(past);
        drop(place);
        if is_right { Tried::Right } else { Tried::Wrong }
    }
}

/// Whether `typed` is `code`. How long that takes says nothing about where they
/// differ.
pub fn is_the_same(code: &str, typed: &str) -> bool {
    let differs = |(one, other): (u8, u8)| one ^ other;
    let pairs = code.bytes().zip(typed.bytes());
    code.len() == typed.len() && pairs.map(differs).fold(0, |all, one| all | one) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_hub::TestClock;
    use time::macros::datetime;
    use tokio::time::Instant;

    async fn waited(tries: &Tries, clock: &Clock, is_right: bool) -> u64 {
        let begun = Instant::now();
        let expected = if is_right { Tried::Right } else { Tried::Wrong };
        assert_eq!(tries.look_at(clock, || is_right).await, expected);
        begun.elapsed().as_secs()
    }

    #[tokio::test(start_paused = true)]
    async fn after_five_wrong_ones_the_pauses_grow_and_the_right_one_ends_them() {
        let hands = TestClock::at(datetime!(2026-12-24 9:00 UTC));
        let (tries, clock) = (Tries::default(), hands.clock());
        let mut pauses = Vec::new();
        for _ in 0..12 {
            pauses.push(waited(&tries, &clock, false).await);
        }
        assert_eq!(pauses, [0, 0, 0, 0, 0, 1, 2, 4, 8, 10, 10, 10]);
        assert_eq!(waited(&tries, &clock, true).await, 10);
        assert_eq!(waited(&tries, &clock, false).await, 0);
        for _ in 0..10 {
            waited(&tries, &clock, false).await;
        }
        hands.pass(COUNTS_FOR);
        assert_eq!(waited(&tries, &clock, false).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn four_wait_and_whoever_gives_up_makes_room() {
        let hands = TestClock::at(datetime!(2026-12-24 9:00 UTC));
        let (tries, clock) = (Tries::default(), hands.clock());
        for _ in 0..12 {
            waited(&tries, &clock, false).await;
        }
        let one = || tries.look_at(&clock, || false);
        let begun = Instant::now();
        let all = tokio::join!(one(), one(), one(), one(), one());
        assert_eq!(all.4, Tried::NotNow);
        assert_eq!(begun.elapsed().as_secs(), 40);
        {
            let gives_up = tokio::time::timeout(FIRST_PAUSE, one());
            assert!(gives_up.await.is_err());
        }
        assert_eq!(waited(&tries, &clock, true).await, 9);
    }

    #[test]
    fn only_the_whole_code_is_the_code() {
        assert!(is_the_same("2580", "2580"));
        for typed in ["", "258", "2581", "25800", "0258"] {
            assert!(!is_the_same("2580", typed), "{typed}");
        }
    }
}

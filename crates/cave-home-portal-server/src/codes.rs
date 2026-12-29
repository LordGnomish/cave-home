// SPDX-License-Identifier: Apache-2.0
//! How many codes a lock takes.
//!
//! Many a lock does not say that a code was wrong: it stays as it is. So every
//! code counts as one that did not work until the lock has moved. After five of
//! them ([`CODES_IN_A_ROW`]) the lock takes one a minute, whoever types it, on
//! whichever page. [`CodesInARow`] decides that.

use crate::limits::{CODES_COUNT_FOR, CODES_IN_A_ROW, PAUSE_BETWEEN_CODES};
use cave_home_tries::{CodesInARow, LockRule};
use parking_lot::Mutex;
use std::collections::HashMap;
use time::OffsetDateTime;
use tokio::time::Instant;

/// How many codes one lock takes.
const RULE: LockRule = LockRule {
    in_a_row: CODES_IN_A_ROW,
    pause: PAUSE_BETWEEN_CODES,
    count_for: CODES_COUNT_FOR,
};

/// The codes there have been for one lock.
struct Past {
    codes: CodesInARow,
    /// When the lock had moved last, at the moment of the last one.
    moved: OffsetDateTime,
}

/// The codes of all locks of a home.
pub struct Codes {
    /// The moment from which the time is counted.
    began: Instant,
    locks: Mutex<HashMap<String, Past>>,
}

impl Default for Codes {
    fn default() -> Self {
        Self {
            began: Instant::now(),
            locks: Mutex::default(),
        }
    }
}

impl Codes {
    /// Whether the lock `id`, which has moved at `moved`, takes a code now. That
    /// one counts already: whoever sends many at once has sent as many.
    pub fn takes_one(&self, id: &str, moved: OffsetDateTime) -> bool {
        let now = self.began.elapsed();
        let mut locks = self.locks.lock();
        let past = locks.entry(id.to_owned()).or_insert_with(|| Past {
            codes: CodesInARow::new(now),
            moved,
        });
        let has_moved = past.moved != moved;
        past.moved = moved;
        let takes_one = past.codes.takes_one(now, has_moved, &RULE);
        drop(locks);
        takes_one
    }

    /// Whether the lock `id` has just had the last code that it takes for a while.
    pub fn has_had_enough(&self, id: &str) -> bool {
        let locks = self.locks.lock();
        locks
            .get(id)
            .is_some_and(|past| past.codes.has_had_enough(&RULE))
    }
}

#[cfg(test)]
mod tests {
    use super::Codes;
    use crate::limits::{CODES_COUNT_FOR, CODES_IN_A_ROW, PAUSE_BETWEEN_CODES};
    use std::time::Duration;
    use time::OffsetDateTime;
    use tokio::time::advance;

    const A_MOMENT: Duration = Duration::from_millis(1);

    /// How many codes `lock` takes at this moment, ten at most.
    fn takes(codes: &Codes, lock: &str, moved: OffsetDateTime) -> usize {
        let ten = 0..10;
        ten.take_while(|_| codes.takes_one(lock, moved)).count()
    }

    #[tokio::test(start_paused = true)]
    async fn after_five_codes_a_lock_takes_one_a_minute() {
        let codes = Codes::default();
        let moved = OffsetDateTime::UNIX_EPOCH;
        assert_eq!(takes(&codes, "lock.a", moved), CODES_IN_A_ROW as usize);
        // The other door is another matter.
        assert!(codes.takes_one("lock.b", moved));
        for _ in 0..3 {
            advance(PAUSE_BETWEEN_CODES.saturating_sub(A_MOMENT)).await;
            assert_eq!(takes(&codes, "lock.a", moved), 0);
            advance(A_MOMENT).await;
            assert_eq!(takes(&codes, "lock.a", moved), 1);
        }
    }

    /// Whoever has opened the door knew the code.
    #[tokio::test(start_paused = true)]
    async fn a_lock_that_has_moved_takes_five_again() {
        let codes = Codes::default();
        let mut moved = OffsetDateTime::UNIX_EPOCH;
        for _ in 0..3 {
            assert_eq!(takes(&codes, "lock.a", moved), CODES_IN_A_ROW as usize);
            moved += Duration::from_secs(1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn codes_from_long_ago_are_forgotten() {
        let codes = Codes::default();
        let moved = OffsetDateTime::UNIX_EPOCH;
        assert_eq!(takes(&codes, "lock.a", moved), CODES_IN_A_ROW as usize);
        advance(CODES_COUNT_FOR.saturating_sub(A_MOMENT)).await;
        assert_eq!(takes(&codes, "lock.a", moved), 1);
        advance(CODES_COUNT_FOR).await;
        assert_eq!(takes(&codes, "lock.a", moved), CODES_IN_A_ROW as usize);
    }
}

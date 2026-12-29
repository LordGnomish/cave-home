// SPDX-License-Identifier: Apache-2.0
//! How many codes a lock takes, or an alarm.
//!
//! Many a lock does not say that a code was wrong: it stays as it is. So every
//! code counts as one that did not work until the lock has moved. After five of
//! them ([`CODES_IN_A_ROW`]) the lock takes one a minute, whoever types it, on
//! whichever page. It is the same with the alarm of another maker, until it has
//! been turned off. [`CodesInARow`] decides that.

use crate::limits::{CODES_COUNT_FOR, CODES_IN_A_ROW, PAUSE_BETWEEN_CODES};
use cave_home_hub::{Home, State};
use cave_home_tries::{CodesInARow, LockRule};
use parking_lot::Mutex;
use std::collections::HashMap;
use time::OffsetDateTime;
use tokio::time::Instant;

/// The platform of the alarm of the house (`cave_home_alarm::home::PLATFORM`). It
/// knows which codes were wrong, and makes a pause after those itself.
const COUNTS_THEM_ITSELF: &str = "manual";

/// How many codes one of them takes.
const RULE: LockRule = LockRule {
    in_a_row: CODES_IN_A_ROW,
    pause: PAUSE_BETWEEN_CODES,
    count_for: CODES_COUNT_FOR,
};

/// The codes there have been for one device.
struct Past {
    codes: CodesInARow,
    /// When somebody had last known the code, as far as the device has said so.
    moved: Option<OffsetDateTime>,
}

/// The codes of all locks and alarms of a home.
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
    /// Whether the device whose state this is takes a code now. That one counts
    /// already: whoever sends many at once has sent as many.
    pub fn may_be_typed(&self, home: &Home, state: &State) -> bool {
        let id = &*state.entity_id;
        let moved = if state.domain == "alarm_control_panel" {
            let own = home.own_entities(COUNTS_THEM_ITSELF);
            if own.iter().any(|one| one.id().as_deref() == Some(id)) {
                return true;
            }
            // Arming it may need no code. Turning it off does.
            (state.state == "disarmed").then_some(state.last_changed)
        } else {
            Some(state.last_changed)
        };
        self.takes_one(id, moved)
    }

    /// Whether the device `id` takes one more. Somebody has known the code at
    /// `moved`, or the device does not say when.
    fn takes_one(&self, id: &str, moved: Option<OffsetDateTime>) -> bool {
        let now = self.began.elapsed();
        let mut locks = self.locks.lock();
        let past = locks.entry(id.to_owned()).or_insert_with(|| Past {
            codes: CodesInARow::new(now),
            moved,
        });
        let has_moved = moved.is_some() && past.moved != moved;
        past.moved = moved.or(past.moved);
        let takes_one = past.codes.takes_one(now, has_moved, &RULE);
        drop(locks);
        takes_one
    }

    /// Whether the device `id` has just had the last code that it takes for a while.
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
    fn takes(codes: &Codes, lock: &str, moved: Option<OffsetDateTime>) -> usize {
        let ten = 0..10;
        ten.take_while(|_| codes.takes_one(lock, moved)).count()
    }

    #[tokio::test(start_paused = true)]
    async fn after_five_codes_a_lock_takes_one_a_minute() {
        let codes = Codes::default();
        let moved = Some(OffsetDateTime::UNIX_EPOCH);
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
            assert_eq!(
                takes(&codes, "lock.a", Some(moved)),
                CODES_IN_A_ROW as usize
            );
            moved += Duration::from_secs(1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn codes_from_long_ago_are_forgotten() {
        let codes = Codes::default();
        let moved = Some(OffsetDateTime::UNIX_EPOCH);
        assert_eq!(takes(&codes, "lock.a", moved), CODES_IN_A_ROW as usize);
        advance(CODES_COUNT_FOR.saturating_sub(A_MOMENT)).await;
        assert_eq!(takes(&codes, "lock.a", moved), 1);
        advance(CODES_COUNT_FOR).await;
        assert_eq!(takes(&codes, "lock.a", moved), CODES_IN_A_ROW as usize);
    }

    /// An alarm that is armed does not say when somebody last knew the code.
    #[tokio::test(start_paused = true)]
    async fn a_device_that_does_not_say_so_takes_no_five_more() {
        let codes = Codes::default();
        let off = Some(OffsetDateTime::UNIX_EPOCH);
        assert_eq!(takes(&codes, "alarm.a", None), CODES_IN_A_ROW as usize);
        assert_eq!(takes(&codes, "alarm.a", None), 0);
        assert_eq!(takes(&codes, "alarm.a", off), CODES_IN_A_ROW as usize);
        // It is armed, and turned off later.
        assert_eq!(takes(&codes, "alarm.a", None), 0);
        assert_eq!(takes(&codes, "alarm.a", off), 0);
        let later = off.map(|off| off + Duration::from_secs(1));
        assert_eq!(takes(&codes, "alarm.a", later), CODES_IN_A_ROW as usize);
    }
}

// SPDX-License-Identifier: Apache-2.0
//! When somebody rings. An Opener says when somebody has rung last, and with a
//! bridge that is new enough whether that is over.

use time::{Duration, OffsetDateTime};

/// Whoever has rung before this time may have left the door.
const OVER: Duration = Duration::MINUTE;

/// What a device says about its bell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ring {
    /// When somebody has rung last.
    pub at: OffsetDateTime,
    /// Whether that is just now, if it says so.
    pub is_now: Option<bool>,
}

/// The last ring that an Opener has told of since it is there.
#[derive(Debug, Default)]
pub struct Bell(Option<OffsetDateTime>);

impl Bell {
    /// It is `now`, and a device tells of its last `ring`. Returns whether
    /// somebody rings: the first word of it can be from last week, it can be told
    /// twice and in any order, and the home can hear of it when it is over.
    pub fn is_told(&mut self, ring: Ring, now: OffsetDateTime) -> bool {
        let before = self.0;
        self.0 = before.max(Some(ring.at));
        let is_news = before.is_some_and(|before| before < ring.at);
        is_news && ring.is_now.unwrap_or(now - ring.at < OVER)
    }

    /// Nobody hears it any more.
    pub const fn is_lost(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const FIRST: OffsetDateTime = datetime!(2026-12-23 18:00 UTC);

    fn ring(at: OffsetDateTime, is_now: Option<bool>) -> Ring {
        Ring { at, is_now }
    }

    #[test]
    fn only_a_later_ring_is_news() {
        let later = FIRST + Duration::MINUTE;
        for is_now in [None, Some(true)] {
            let mut bell = Bell::default();
            let mut is_told = |at| bell.is_told(ring(at, is_now), at);
            assert!(!is_told(FIRST), "it was found like that");
            assert!(!is_told(FIRST));
            assert!(is_told(later));
            for old in [FIRST, later] {
                assert!(!is_told(old), "{old}");
            }
            bell.is_lost();
            let next = later + Duration::MINUTE;
            assert!(!bell.is_told(ring(next, is_now), next), "nobody has heard");
        }
    }

    #[test]
    fn a_ring_that_is_over_is_no_news() {
        let at = FIRST + Duration::HOUR;
        for (is_now, seconds, expected) in [
            (None, 0, true),
            (None, 59, true),
            (None, 60, false),
            // The clock of a bridge can be another one.
            (None, -5, true),
            (Some(true), 3600, true),
            (Some(false), 0, false),
        ] {
            let mut bell = Bell::default();
            assert!(!bell.is_told(ring(FIRST, is_now), FIRST));
            let now = at + Duration::seconds(seconds);
            let is_told = bell.is_told(ring(at, is_now), now);
            assert_eq!(is_told, expected, "{is_now:?}, {seconds}");
            assert!(!bell.is_told(ring(at, Some(true)), at), "it is known now");
        }
    }
}

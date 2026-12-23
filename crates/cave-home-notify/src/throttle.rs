//! De-duplication and rate limiting — keeping a household from being spammed.
//!
//! Two independent guards, both modelled as pure logic over caller-supplied
//! state and a caller-supplied integer clock (no time crate, Charter pure-logic
//! rule):
//!
//! - [`DedupCache`] collapses *identical* notifications (same topic+title+body,
//!   the [`DedupKey`]) seen within a window. A
//!   re-fire of the same alert one second later is suppressed; the same alert an
//!   hour later is allowed through again.
//! - [`RateLimiter`] is a token bucket *per topic*: a topic refills at a steady
//!   rate up to a burst ceiling, and each notification spends one token. When
//!   the bucket is empty the notification is throttled until it refills.
//!
//! Both take the current [`Tick`] from the caller and never read the clock
//! themselves, so they are deterministic and trivially testable.

use std::collections::HashMap;

use crate::notification::{DedupKey, Notification, Tick};
use crate::topic::Topic;

/// A small de-duplication cache keyed by notification content.
///
/// "Within `window` ticks of an identical notification" counts as a duplicate.
#[derive(Debug, Clone)]
pub struct DedupCache {
    window: Tick,
    last_seen: HashMap<DedupKey, Tick>,
}

impl DedupCache {
    /// Build a cache that suppresses repeats seen within `window` ticks.
    ///
    /// A `window` of `0` disables suppression (every notification is fresh).
    #[must_use]
    pub fn new(window: Tick) -> Self {
        Self {
            window,
            last_seen: HashMap::new(),
        }
    }

    /// Offer a notification to the cache.
    ///
    /// Returns `true` if it should be delivered (it is new, or the previous
    /// identical one is older than the window) and records it. Returns `false`
    /// if it is a duplicate within the window — in which case nothing is
    /// recorded and the original window is preserved.
    pub fn admit(&mut self, n: &Notification) -> bool {
        if self.is_repeat(n) {
            return false;
        }
        self.last_seen.insert(n.dedup_key(), n.created_at());
        true
    }

    /// Whether [`admit`](Self::admit) would hold this notification back.
    /// Nothing is recorded.
    #[must_use]
    pub fn is_repeat(&self, n: &Notification) -> bool {
        // Saturating: a clock that went backwards never under-flows; such a
        // notification is treated as within-window (suppressed).
        let is_near = |&prev: &Tick| n.created_at().saturating_sub(prev) < self.window;
        self.last_seen.get(&n.dedup_key()).is_some_and(is_near)
    }

    /// Forget everything about `topic`: what it had is not there any more, and
    /// can be said again.
    pub fn forget(&mut self, topic: &Topic) {
        self.last_seen
            .retain(|key, _| key.topic() != topic.as_str());
    }

    /// Drop entries last seen more than `window` ticks before `now`, freeing
    /// memory for keys that can no longer cause a suppression. Pure maintenance;
    /// it never changes an [`admit`](Self::admit) outcome.
    pub fn prune(&mut self, now: Tick) {
        let window = self.window;
        self.last_seen
            .retain(|_, &mut seen| now.saturating_sub(seen) < window);
    }

    /// How many distinct keys are currently remembered.
    #[must_use]
    pub fn tracked(&self) -> usize {
        self.last_seen.len()
    }
}

/// A per-topic token bucket.
///
/// Each topic gets `burst` tokens to start; tokens refill at one per
/// `refill_interval` ticks up to the `burst` ceiling. Each admitted
/// notification spends one token.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    burst: u32,
    refill_interval: Tick,
    buckets: HashMap<String, Bucket>,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: u32,
    last_refill: Tick,
}

impl RateLimiter {
    /// A limiter giving each topic `burst` tokens, refilling one token every
    /// `refill_interval` ticks.
    ///
    /// A `refill_interval` of `0` means "never refill" — the bucket is a pure
    /// quota of `burst` notifications per topic.
    #[must_use]
    pub fn new(burst: u32, refill_interval: Tick) -> Self {
        Self {
            burst,
            refill_interval,
            buckets: HashMap::new(),
        }
    }

    /// Offer a notification to the limiter at its creation tick.
    ///
    /// Returns `true` and spends a token if the topic's bucket has one;
    /// otherwise returns `false` and spends nothing.
    pub fn admit(&mut self, n: &Notification) -> bool {
        self.take(n.topic().as_str(), n.created_at())
    }

    /// Spend a token of the bucket `key`, that of a topic, an account or an
    /// address say. Returns whether there was one.
    pub fn take(&mut self, key: &str, now: Tick) -> bool {
        let bucket = self.refilled(key, now);
        let has_one = bucket.tokens > 0;
        self.buckets.insert(
            key.to_owned(),
            Bucket {
                tokens: bucket.tokens.saturating_sub(1),
                ..bucket
            },
        );
        has_one
    }

    /// How long the bucket `key` needs from `now` on until it has a token:
    /// `0` if it has one. One that never refills says [`Tick::MAX`].
    #[must_use]
    pub fn wait(&self, key: &str, now: Tick) -> Tick {
        let bucket = self.refilled(key, now);
        if bucket.tokens > 0 {
            0
        } else if self.refill_interval == 0 {
            Tick::MAX
        } else {
            let passed = now.saturating_sub(bucket.last_refill);
            self.refill_interval.saturating_sub(passed)
        }
    }

    /// Forget the buckets that are full again: they are as good as new.
    pub fn forget_rested(&mut self, now: Tick) {
        let full: Vec<String> = self
            .buckets
            .keys()
            .filter(|key| self.refilled(key, now).tokens >= self.burst)
            .cloned()
            .collect();
        for key in full {
            self.buckets.remove(&key);
        }
    }

    /// How many buckets are remembered.
    #[must_use]
    pub fn known(&self) -> usize {
        self.buckets.len()
    }

    /// The bucket `key` as it is at `now`.
    fn refilled(&self, key: &str, now: Tick) -> Bucket {
        let mut bucket = self.buckets.get(key).copied().unwrap_or(Bucket {
            tokens: self.burst,
            last_refill: now,
        });
        // `checked_div` yields None for a zero interval ("never refill"); the
        // `> 0` filter skips the case where not enough time has passed yet.
        let elapsed = now.saturating_sub(bucket.last_refill);
        if let Some(gained) = elapsed
            .checked_div(self.refill_interval)
            .filter(|&gained| gained > 0)
        {
            // Saturate the add and clamp to the burst ceiling.
            let gained_u32 = u32::try_from(gained).unwrap_or(u32::MAX);
            bucket.tokens = bucket.tokens.saturating_add(gained_u32).min(self.burst);
            // Advance the refill clock by the consumed intervals only, so
            // leftover fractional time still counts toward the next token.
            bucket.last_refill = bucket
                .last_refill
                .saturating_add(gained * self.refill_interval);
        }
        bucket
    }

    /// Tokens currently available for a topic (after no further refill), for
    /// inspection / tests. A topic never seen yet reports its full `burst`.
    #[must_use]
    pub fn available(&self, topic: &str) -> u32 {
        self.buckets.get(topic).map_or(self.burst, |b| b.tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::priority::Priority;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn topic(name: &str) -> Result<Topic, crate::topic::TopicError> {
        Topic::new(name)
    }

    fn note_at(t: &str, tick: Tick) -> Result<Notification, Box<dyn std::error::Error>> {
        Ok(Notification::new(topic(t)?, "Leak", "Kitchen", tick).with_priority(Priority::High))
    }

    // ---- dedup ----

    /// Whoever looks first leaves nothing behind.
    #[test]
    fn dedup_can_be_asked_without_recording() -> TestResult {
        let mut cache = DedupCache::new(60);
        assert!(!cache.is_repeat(&note_at("leak", 0)?));
        assert!(!cache.is_repeat(&note_at("leak", 1)?));
        assert!(cache.admit(&note_at("leak", 2)?));
        assert!(cache.is_repeat(&note_at("leak", 61)?));
        assert!(!cache.is_repeat(&note_at("leak", 62)?));
        Ok(())
    }

    #[test]
    fn dedup_forgets_what_is_gone() -> TestResult {
        let mut cache = DedupCache::new(60);
        assert!(cache.admit(&note_at("leak", 0)?) && cache.admit(&note_at("door", 0)?));
        cache.forget(|key| key.topic() == "leak" && key.body() == "Kitchen");
        assert!(cache.admit(&note_at("leak", 1)?));
        assert!(!cache.admit(&note_at("door", 1)?));
        Ok(())
    }

    #[test]
    fn dedup_suppresses_identical_within_window() -> TestResult {
        let mut cache = DedupCache::new(60);
        assert!(cache.admit(&note_at("leak", 0)?));
        // 30s later, same content -> suppressed.
        assert!(!cache.admit(&note_at("leak", 30)?));
        assert!(!cache.admit(&note_at("leak", 59)?));
        Ok(())
    }

    #[test]
    fn dedup_allows_after_window_boundary() -> TestResult {
        let mut cache = DedupCache::new(60);
        assert!(cache.admit(&note_at("leak", 0)?));
        // Exactly at the window edge: elapsed == window is NOT "within" -> allow.
        assert!(cache.admit(&note_at("leak", 60)?));
        // And that re-arms the window from 60.
        assert!(!cache.admit(&note_at("leak", 90)?));
        Ok(())
    }

    #[test]
    fn dedup_zero_window_never_suppresses() -> TestResult {
        let mut cache = DedupCache::new(0);
        assert!(cache.admit(&note_at("leak", 0)?));
        assert!(cache.admit(&note_at("leak", 0)?));
        Ok(())
    }

    #[test]
    fn dedup_distinguishes_content() -> TestResult {
        let mut cache = DedupCache::new(1000);
        let a = Notification::new(topic("leak")?, "Leak", "Kitchen", 0);
        let b = Notification::new(topic("leak")?, "Leak", "Bathroom", 1);
        assert!(cache.admit(&a));
        assert!(cache.admit(&b)); // different body -> not a duplicate
        Ok(())
    }

    #[test]
    fn dedup_prune_drops_stale_keys() -> TestResult {
        let mut cache = DedupCache::new(60);
        assert!(cache.admit(&note_at("leak", 0)?));
        assert_eq!(cache.tracked(), 1);
        cache.prune(1000); // far past the window
        assert_eq!(cache.tracked(), 0);
        Ok(())
    }

    #[test]
    fn dedup_handles_backwards_clock_as_within_window() -> TestResult {
        let mut cache = DedupCache::new(60);
        assert!(cache.admit(&note_at("leak", 100)?));
        // A notification stamped earlier than the last seen is suppressed
        // rather than panicking on underflow.
        assert!(!cache.admit(&note_at("leak", 50)?));
        Ok(())
    }

    // ---- rate limit ----

    #[test]
    fn rate_limit_spends_the_burst_then_throttles() -> TestResult {
        let mut rl = RateLimiter::new(3, 10);
        assert!(rl.admit(&note_at("leak", 0)?));
        assert!(rl.admit(&note_at("leak", 0)?));
        assert!(rl.admit(&note_at("leak", 0)?));
        // Burst exhausted, no time passed -> throttled.
        assert!(!rl.admit(&note_at("leak", 0)?));
        assert_eq!(rl.available("leak"), 0);
        Ok(())
    }

    #[test]
    fn rate_limit_refills_one_token_per_interval() -> TestResult {
        let mut rl = RateLimiter::new(1, 10);
        assert!(rl.admit(&note_at("leak", 0)?)); // spends the only token
        assert!(!rl.admit(&note_at("leak", 5)?)); // half an interval, no refill
        assert!(rl.admit(&note_at("leak", 10)?)); // one interval -> one token back
        assert!(!rl.admit(&note_at("leak", 11)?));
        Ok(())
    }

    #[test]
    fn rate_limit_refill_clamps_to_burst() -> TestResult {
        let mut rl = RateLimiter::new(2, 10);
        assert!(rl.admit(&note_at("leak", 0)?));
        // A long idle gap would refill many tokens, but the ceiling is 2.
        assert!(rl.admit(&note_at("leak", 10_000)?));
        assert!(rl.admit(&note_at("leak", 10_000)?));
        assert!(!rl.admit(&note_at("leak", 10_000)?));
        Ok(())
    }

    #[test]
    fn rate_limit_is_per_topic() -> TestResult {
        let mut rl = RateLimiter::new(1, 10);
        assert!(rl.admit(&note_at("leak", 0)?));
        assert!(!rl.admit(&note_at("leak", 0)?));
        // A different topic has its own independent bucket.
        assert!(rl.admit(&note_at("door", 0)?));
        Ok(())
    }

    #[test]
    fn rate_limit_zero_interval_is_a_fixed_quota() -> TestResult {
        let mut rl = RateLimiter::new(2, 0);
        assert!(rl.admit(&note_at("leak", 0)?));
        assert!(rl.admit(&note_at("leak", 1_000_000)?));
        // Never refills, so the third is throttled no matter how much time passes.
        assert!(!rl.admit(&note_at("leak", u64::MAX)?));
        Ok(())
    }

    #[test]
    fn rate_limit_unseen_topic_reports_full_burst() {
        let rl = RateLimiter::new(5, 10);
        assert_eq!(rl.available("never-touched"), 5);
    }
}

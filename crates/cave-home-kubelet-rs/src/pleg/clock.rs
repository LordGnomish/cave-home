// SPDX-License-Identifier: Apache-2.0
// Portions of Kubernetes (Apache-2.0): copyright 2014-2025 The Kubernetes Authors
//! `Clock` abstraction so that nothing in production calls `Instant::now()`
//! directly. Hand-port of `staging/src/k8s.io/utils/clock/`.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Pluggable clock — tests inject `MockClock` so PLEG diffs are deterministic.
pub trait Clock: Send + Sync {
    /// Wall-clock unix-millis.
    fn now_unix_millis(&self) -> i64;
}

/// Real wall clock.
#[derive(Default)]
pub struct SystemClock;

impl SystemClock {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Clock for SystemClock {
    fn now_unix_millis(&self) -> i64 {
        // Pre-1970 system clock — rare but well-defined: return 0. Saturate
        // rather than truncate (now is well below 2^63 ms anyway).
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    }
}

/// Test clock — explicit `set` / `advance` helpers.
pub struct MockClock {
    millis: AtomicI64,
}

impl Default for MockClock {
    fn default() -> Self {
        Self::new(0)
    }
}

impl MockClock {
    #[must_use]
    pub const fn new(initial_millis: i64) -> Self {
        Self {
            millis: AtomicI64::new(initial_millis),
        }
    }

    pub fn set(&self, millis: i64) {
        self.millis.store(millis, Ordering::SeqCst);
    }

    pub fn advance(&self, by_millis: i64) {
        self.millis.fetch_add(by_millis, Ordering::SeqCst);
    }
}

impl Clock for MockClock {
    fn now_unix_millis(&self) -> i64 {
        self.millis.load(Ordering::SeqCst)
    }
}

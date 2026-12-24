// SPDX-License-Identifier: Apache-2.0
//! Which rules have led to what happens at the moment.
//!
//! A rule is an entity, and each of its runs changes that entity twice. Rules
//! can look at such entities, also at their own, and each other's. What a rule
//! writes down about its runs never starts it again, not even by way of other
//! rules. In Home Assistant, release 2026.5.2, such rules start each other
//! without an end.
//!
//! This is only about the entities of rules. A rule that switches a lamp and
//! is started by that lamp starts itself, there as well as here, until it rests
//! (`circles.rs`).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The ids of rules that have led to something, one because of the other.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cause(Arc<BTreeSet<String>>);

thread_local! {
    static NOW: RefCell<Cause> = RefCell::default();
}

/// Puts back what was the cause before, also after a panic.
struct Before(Cause);

impl Drop for Before {
    fn drop(&mut self) {
        NOW.set(std::mem::take(&mut self.0));
    }
}

impl Cause {
    /// That of what this thread is telling the home at the moment.
    pub fn now() -> Self {
        NOW.with_borrow(Self::clone)
    }

    pub fn has(&self, rule: &str) -> bool {
        self.0.contains(rule)
    }

    pub fn any(&self, is_so: impl FnMut(&str) -> bool) -> bool {
        let mut is_so = is_so;
        self.0.iter().any(|name| is_so(name))
    }

    /// The same with `rule` behind the others.
    pub fn and(&self, rule: &str) -> Self {
        let mut all = (*self.0).clone();
        all.insert(rule.to_owned());
        Self(Arc::new(all))
    }

    /// These rules and `others`.
    pub fn with(&self, others: &Self) -> Self {
        if others.0.is_subset(&self.0) {
            return self.clone();
        }
        Self(Arc::new(self.0.union(&others.0).cloned().collect()))
    }

    /// Everything that `step` tells the home has this cause.
    pub fn of<T>(self, step: impl FnOnce() -> T) -> T {
        let before = Before(NOW.replace(self));
        let done = step();
        drop(before);
        done
    }
}

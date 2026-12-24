// SPDX-License-Identifier: Apache-2.0
//! Which bridge has what, in a home with several of them.
//!
//! The home also knows lamps from before its last start. One that no bridge has
//! any more is removed, and with it the name and the room that a person has
//! given it. So that takes all of them to have looked.

use super::shown::Key;
use parking_lot::Mutex;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// What all bridges of the home have.
#[derive(Clone, Default)]
pub struct Claims(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    /// By the ids of the bridges.
    bridges: BTreeMap<String, Claim>,
    /// Whether there may be a bridge that nobody can say anything about.
    is_unclear: bool,
    /// Since when nobody has it.
    strangers: HashMap<Key, Instant>,
}

/// What one bridge has.
#[derive(Default)]
struct Claim {
    /// When it has said last what it knows, `None` while it does not answer.
    looked_at: Option<Instant>,
    things: HashSet<Key>,
    /// The names of its rooms.
    rooms: BTreeSet<String>,
}

/// What becomes of something that a bridge does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// Another bridge has it, or nobody can say.
    Stays,
    /// No bridge has it. That may change when they look again.
    Waits,
    Goes,
}

impl Claims {
    /// There is a bridge with the id `bridge`, which has not said anything yet.
    pub fn add(&self, bridge: &str) {
        let mut inner = self.0.lock();
        inner.bridges.insert(bridge.to_owned(), Claim::default());
        inner.strangers.clear();
    }

    /// The bridge is no part of the home any more. `digits` are the last ones of
    /// its id, or all of them.
    pub fn remove(&self, digits: &str) {
        let mut inner = self.0.lock();
        let before = inner.bridges.len();
        inner.bridges.retain(|id, _| !id.ends_with(digits));
        if inner.bridges.len() < before {
            inner.strangers.clear();
        }
    }

    /// Say whether there may be a bridge that nobody can say anything about.
    pub fn is_unclear(&self, is_unclear: bool) {
        self.0.lock().is_unclear = is_unclear;
    }

    /// The bridge has just said everything it knows.
    pub fn has_looked(&self, bridge: &str) {
        if let Some(claim) = self.0.lock().bridges.get_mut(bridge) {
            claim.looked_at = Some(Instant::now());
        }
    }

    /// The bridge does not answer any more. What it has stays its own.
    pub fn is_away(&self, bridge: &str) {
        let mut inner = self.0.lock();
        if let Some(claim) = inner.bridges.get_mut(bridge) {
            claim.looked_at = None;
        }
        inner.strangers.clear();
    }

    /// The bridge has `things`, and rooms that are called `rooms`.
    pub fn has(&self, bridge: &str, things: HashSet<Key>, rooms: BTreeSet<String>) {
        let mut inner = self.0.lock();
        inner.strangers.retain(|key, _| !things.contains(key));
        if let Some(claim) = inner.bridges.get_mut(bridge) {
            claim.things = things;
            claim.rooms = rooms;
        }
    }

    /// The names of the rooms of all bridges but this one.
    pub fn rooms_of_others(&self, bridge: &str) -> BTreeSet<String> {
        self.0.lock().rooms_of_others(bridge)
    }

    /// What becomes of `key`, which is in the home and which `bridge` does not
    /// know, if it is one that asks. It goes when no bridge has it, and none has
    /// found it either when it has looked again after `patience`.
    pub fn fate(&self, bridge: Option<&str>, key: &Key, patience: Duration) -> Fate {
        self.0.lock().fate(bridge, key, patience)
    }
}

impl Inner {
    fn rooms_of_others(&self, bridge: &str) -> BTreeSet<String> {
        let others = self.bridges.iter().filter(|(id, _)| *id != bridge);
        others.flat_map(|(_, claim)| claim.rooms.clone()).collect()
    }

    fn fate(&mut self, bridge: Option<&str>, key: &Key, patience: Duration) -> Fate {
        let may_have = |claim: &Claim| claim.looked_at.is_none() || claim.things.contains(key);
        if self.is_unclear || self.bridges.values().any(may_have) {
            return Fate::Stays;
        }
        let since = *self
            .strangers
            .entry(key.clone())
            .or_insert_with(Instant::now);
        let has_looked_again = |claim: &Claim| {
            claim
                .looked_at
                .is_some_and(|looked_at| looked_at >= since + patience)
        };
        if since.elapsed() < patience || !self.bridges.values().all(has_looked_again) {
            // One that has done its part need not look again: the last one does
            // it.
            let asks = bridge.and_then(|bridge| self.bridges.get(bridge));
            return if asks.is_some_and(has_looked_again) {
                Fate::Stays
            } else {
                Fate::Waits
            };
        }
        self.strangers.remove(key);
        Fate::Goes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;

    const PATIENCE: Duration = Duration::from_secs(10);

    fn thing(id: &str) -> Key {
        ("light".to_owned(), id.to_owned())
    }

    /// The bridge has looked, and has the thing `id` alone.
    fn looks(claims: &Claims, bridge: &str, id: &str) {
        claims.has_looked(bridge);
        claims.has(bridge, HashSet::from([thing(id)]), BTreeSet::new());
    }

    #[tokio::test(start_paused = true)]
    async fn something_goes_when_every_bridge_has_looked_twice() {
        let claims = Claims::default();
        claims.add("a");
        claims.add("b");
        let fate = |id: &str| claims.fate(Some("a"), &thing(id), PATIENCE);
        // Whoever has not said anything may have it.
        looks(&claims, "a", "1");
        assert_eq!(fate("3"), Fate::Stays);
        looks(&claims, "b", "2");
        assert_eq!((fate("2"), fate("3")), (Fate::Stays, Fate::Waits));
        advance(PATIENCE).await;
        assert_eq!(fate("3"), Fate::Waits);
        looks(&claims, "a", "1");
        // This one need not be asked again and again until the other one says
        // something.
        assert_eq!(fate("3"), Fate::Stays);
        assert_eq!(claims.fate(Some("b"), &thing("3"), PATIENCE), Fate::Waits);
        looks(&claims, "b", "2");
        assert_eq!(fate("3"), Fate::Goes);
    }

    #[tokio::test(start_paused = true)]
    async fn the_wait_begins_again_when_a_bridge_was_away() {
        let claims = Claims::default();
        claims.add("a");
        let fate = || claims.fate(Some("a"), &thing("3"), PATIENCE);
        looks(&claims, "a", "1");
        assert_eq!(fate(), Fate::Waits);
        claims.is_away("a");
        assert_eq!(fate(), Fate::Stays);
        advance(PATIENCE).await;
        looks(&claims, "a", "1");
        assert_eq!(fate(), Fate::Waits);
        claims.is_unclear(true);
        advance(PATIENCE).await;
        looks(&claims, "a", "1");
        assert_eq!(fate(), Fate::Stays);
        claims.is_unclear(false);
        assert_eq!(fate(), Fate::Goes);
    }
}

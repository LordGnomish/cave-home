// SPDX-License-Identifier: Apache-2.0
//! What has happened since the last segment: in memory, and in the log.

use super::segment::DAY;
use super::value::{Description, Entry, Move, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Something with its time and the number of the log it is in.
#[derive(Debug, Clone)]
struct Logged<T> {
    at: i64,
    what: T,
    log: u64,
}

/// The states and descriptions of one entity, in the order of their times. No
/// two states have the same time.
#[derive(Debug, Clone, Default)]
pub struct HotEntity {
    states: Vec<Logged<Value>>,
    descriptions: Vec<Logged<Arc<Description>>>,
}

impl HotEntity {
    /// The states from `from` on and before `to`.
    pub fn states(&self, from: i64, to: i64) -> Vec<Entry> {
        let first = self.states.partition_point(|state| state.at < from);
        let states = self.states[first..].iter();
        let states = states.take_while(|state| state.at < to);
        let entry = |state: &Logged<Value>| Entry {
            at: state.at,
            value: state.what.clone(),
        };
        states.map(entry).collect()
    }

    /// Have no two states at the same time.
    fn spread(&mut self) {
        let mut free = 0;
        for state in &mut self.states {
            state.at = state.at.max(free);
            free = state.at + 1;
        }
    }

    pub fn descriptions(&self) -> Vec<(i64, Arc<Description>)> {
        let all = self.descriptions.iter();
        all.map(|it| (it.at, it.what.clone())).collect()
    }
}

/// Move what is in the logs from `first` on by `by` milliseconds.
fn shift<T>(list: &mut [Logged<T>], first: u64, by: i64) {
    for logged in list.iter_mut().filter(|logged| logged.log >= first) {
        logged.at = logged.at.saturating_add(by).max(0);
    }
    list.sort_by_key(|logged| logged.at);
}

#[derive(Debug, Clone, Default)]
pub struct Hot {
    pub entities: BTreeMap<Arc<str>, HotEntity>,
    /// How many states there are.
    pub len: usize,
}

impl Hot {
    /// Add a state of the entity `id`, about which `known` is known. Returns
    /// its time, which is the next free one when there is a state at `at`
    /// already, unless it is the same.
    pub fn insert(
        &mut self,
        id: &Arc<str>,
        mut at: i64,
        value: Value,
        log: u64,
        known: Option<&Arc<Description>>,
    ) -> i64 {
        let entity = self.entities.entry(id.clone()).or_default();
        if entity.descriptions.is_empty() {
            let known = known.cloned();
            entity
                .descriptions
                .extend(known.map(|what| Logged { at, what, log }));
        }
        let told = at;
        let mut place = entity.states.partition_point(|state| state.at < at);
        while entity.states.get(place).is_some_and(|state| state.at == at) {
            at += 1;
            place += 1;
        }
        let same = place
            .checked_sub(1)
            .and_then(|last| entity.states.get(last));
        if same.is_some_and(|same| same.at + 1 == at && at > told && same.what == value) {
            return same.map_or(at, |same| same.at);
        }
        let what = value;
        entity.states.insert(place, Logged { at, what, log });
        self.len += 1;
        at
    }

    pub fn describe(&mut self, id: &Arc<str>, at: i64, what: Arc<Description>, log: u64) {
        let entity = self.entities.entry(id.clone()).or_default();
        let place = entity.descriptions.partition_point(|it| it.at <= at);
        entity.descriptions.insert(place, Logged { at, what, log });
    }

    /// Have an entity under another id, or not at all.
    pub fn move_entity(&mut self, it: &Move) {
        for (earlier, entity) in std::mem::take(&mut self.entities) {
            let Some(id) = it.now(&earlier) else {
                self.len -= entity.states.len();
                continue;
            };
            let known = self.entities.entry(id.clone()).or_default();
            // Of two in one moment the later one in the list counts: that of
            // the entity that had the id already, and never that nothing is
            // known.
            let place = if id == earlier { known.states.len() } else { 0 };
            known.states.splice(place..place, entity.states);
            known.descriptions.extend(entity.descriptions);
            known
                .states
                .sort_by_key(|state| (state.at, state.what != Value::Nothing));
            known.descriptions.sort_by_key(|it| it.at);
            known.spread();
        }
    }

    /// The clock was wrong: see [`Op::Shift`](super::log::Op::Shift).
    pub fn shift(&mut self, first: u64, by: i64) {
        for entity in self.entities.values_mut() {
            shift(&mut entity.descriptions, first, by);
            shift(&mut entity.states, first, by);
            entity.spread();
        }
    }

    /// The days, since 1970 in UTC, in which something happened.
    pub fn days(&self) -> BTreeSet<i64> {
        let entities = self.entities.values();
        let times = entities.flat_map(|entity| {
            let descriptions = entity.descriptions.iter().map(|it| it.at);
            entity.states.iter().map(|it| it.at).chain(descriptions)
        });
        times.map(|at| at.div_euclid(DAY)).collect()
    }
}

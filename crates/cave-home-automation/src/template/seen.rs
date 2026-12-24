// SPDX-License-Identifier: Apache-2.0
//! What a template has looked at while it ran, and so what can change its
//! answer.
//!
//! # Upstream: `homeassistant/helpers/template/render_info.py`

use std::cell::RefCell;
use std::collections::BTreeSet;

/// What a template has asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    entities: BTreeSet<String>,
    domains: BTreeSet<String>,
    /// All states.
    is_all: bool,
    /// What time it is.
    pub time: bool,
}

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::default();
}

impl Seen {
    /// What `step` gives, and what the templates in it have looked at.
    pub fn of<T>(step: impl FnOnce() -> T) -> (T, Self) {
        let before = SEEN.take();
        let given = step();
        (given, SEEN.replace(before))
    }

    /// Whether a change of `entity_id` can change the answer.
    pub fn has(&self, entity_id: &str) -> bool {
        let domain = entity_id.split_once('.').map_or("", |(domain, _)| domain);
        self.is_all || self.domains.contains(domain) || self.entities.contains(entity_id)
    }

    /// Whether it has looked at `entity_id` by its name.
    pub fn names(&self, entity_id: &str) -> bool {
        self.entities.contains(entity_id)
    }

    pub fn add(&mut self, other: Self) {
        self.entities.extend(other.entities);
        self.domains.extend(other.domains);
        self.is_all |= other.is_all;
        self.time |= other.time;
    }
}

pub fn entity(id: &str) {
    SEEN.with_borrow_mut(|seen| seen.entities.insert(id.to_ascii_lowercase()));
}

pub fn domain(name: &str) {
    SEEN.with_borrow_mut(|seen| seen.domains.insert(name.to_owned()));
}

pub fn everything() {
    SEEN.with_borrow_mut(|seen| seen.is_all = true);
}

pub fn time() {
    SEEN.with_borrow_mut(|seen| seen.time = true);
}

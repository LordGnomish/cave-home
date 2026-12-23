// SPDX-License-Identifier: Apache-2.0
//! The sessions that are stored for clients that are away: who has been away
//! longest, which session ends next, and which Will is published next.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

/// A client that is away.
struct Leave {
    /// Which one it was to leave: they are numbered in that order.
    number: u64,
    /// When its session ends; `None` when that has no end.
    end: Option<Instant>,
    /// Until when its Will is held back, if it is.
    will: Option<Instant>,
}

impl Leave {
    /// When there is something to be done, whichever comes first.
    fn due(&self) -> Option<(Instant, u64)> {
        let first = [self.end, self.will].into_iter().flatten().min()?;
        Some((first, self.number))
    }
}

/// The clients that are away and have a session.
#[derive(Default)]
pub struct Away {
    clients: HashMap<String, Leave>,
    /// The client identifiers in the order in which the clients left.
    order: BTreeMap<u64, String>,
    /// [`Leave::due`] of each client for which there is something to be done,
    /// the next one first.
    due: BTreeSet<(Instant, u64)>,
    /// The number of the last one that left.
    last: u64,
}

impl Away {
    /// How many sessions are stored.
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// `client_id` has left, and its session ends at `end`.
    pub fn insert(&mut self, client_id: &str, end: Option<Instant>) {
        self.remove(client_id);
        self.last += 1;
        let leave = Leave {
            number: self.last,
            end,
            will: None,
        };
        self.order.insert(leave.number, client_id.to_owned());
        self.due.extend(leave.due());
        self.clients.insert(client_id.to_owned(), leave);
    }

    /// `client_id` is back, or its session has ended.
    pub fn remove(&mut self, client_id: &str) {
        if let Some(leave) = self.clients.remove(client_id) {
            self.order.remove(&leave.number);
            if let Some(due) = leave.due() {
                self.due.remove(&due);
            }
        }
    }

    /// The session of `client_id` ends at `end` from here on.
    pub fn set_end(&mut self, client_id: &str, end: Option<Instant>) {
        self.change(client_id, |leave| leave.end = end);
    }

    /// The Will of `client_id` is held back until `moment`. Returns `false` if
    /// the client is not away: it has no session in which the Will could
    /// wait. A Will that is held back already stays so until its own moment.
    pub fn hold_will(&mut self, client_id: &str, moment: Instant) -> bool {
        self.change(client_id, |leave| {
            leave.will.get_or_insert(moment);
        })
    }

    /// The Will of `client_id` is not held back any more.
    pub fn release_will(&mut self, client_id: &str) {
        self.change(client_id, |leave| leave.will = None);
    }

    /// Change the entry of `client_id`. Returns whether there is one.
    fn change(&mut self, client_id: &str, change: impl FnOnce(&mut Leave)) -> bool {
        let Some(leave) = self.clients.get_mut(client_id) else {
            return false;
        };
        if let Some(due) = leave.due() {
            self.due.remove(&due);
        }
        change(leave);
        self.due.extend(leave.due());
        true
    }

    /// Whether the session of `client_id` has come to its end at `now`.
    pub fn has_ended(&self, client_id: &str, now: Instant) -> bool {
        let leave = self.clients.get(client_id);
        leave.is_some_and(|leave| leave.end.is_some_and(|end| end <= now))
    }

    /// The client that has been away longest.
    pub fn longest(&self) -> Option<&str> {
        self.order.values().next().map(String::as_str)
    }

    /// The clients that are away, the one that has been away longest first.
    pub fn clients(&self) -> impl Iterator<Item = &str> {
        self.order.values().map(String::as_str)
    }

    /// The client for which there is something to be done next, and when.
    pub fn next_due(&self) -> Option<(Instant, &str)> {
        let (due, number) = self.due.first()?;
        Some((*due, self.order.get(number)?))
    }
}

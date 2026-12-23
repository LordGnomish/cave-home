// SPDX-License-Identifier: Apache-2.0
//! The sessions that are stored for clients that are away: who has been away
//! longest, and which session is due next.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

/// A client that is away.
struct Leave {
    /// Which one it was to leave: they are numbered in that order.
    number: u64,
    /// When there is something to be done about its session; `None` when that
    /// is never.
    due: Option<Instant>,
}

/// The clients that are away and have a session.
#[derive(Default)]
pub struct Away {
    clients: HashMap<String, Leave>,
    /// The client identifiers in the order in which the clients left.
    order: BTreeMap<u64, String>,
    /// The sessions that are due some time, the next one first.
    due: BTreeSet<(Instant, u64)>,
    /// The number of the last one that left.
    last: u64,
}

impl Away {
    /// How many sessions are stored.
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// `client_id` has left, and its session is due at `due`.
    pub fn insert(&mut self, client_id: &str, due: Option<Instant>) {
        self.remove(client_id);
        self.last += 1;
        let number = self.last;
        self.order.insert(number, client_id.to_owned());
        self.due.extend(due.map(|due| (due, number)));
        self.clients
            .insert(client_id.to_owned(), Leave { number, due });
    }

    /// `client_id` is back, or its session has ended.
    pub fn remove(&mut self, client_id: &str) {
        if let Some(Leave { number, due }) = self.clients.remove(client_id) {
            self.order.remove(&number);
            if let Some(due) = due {
                self.due.remove(&(due, number));
            }
        }
    }

    /// The session of `client_id` is due at `due` from here on.
    pub fn set_due(&mut self, client_id: &str, due: Option<Instant>) {
        if let Some(leave) = self.clients.get_mut(client_id) {
            if let Some(before) = std::mem::replace(&mut leave.due, due) {
                self.due.remove(&(before, leave.number));
            }
            self.due.extend(due.map(|due| (due, leave.number)));
        }
    }

    /// The client that has been away longest.
    pub fn longest(&self) -> Option<&str> {
        self.order.values().next().map(String::as_str)
    }

    /// The clients that are away, the one that has been away longest first.
    pub fn clients(&self) -> impl Iterator<Item = &str> {
        self.order.values().map(String::as_str)
    }

    /// The client whose session is due next, and when.
    pub fn next_due(&self) -> Option<(Instant, &str)> {
        let (due, number) = self.due.first()?;
        Some((*due, self.order.get(number)?))
    }
}

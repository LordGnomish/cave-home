// SPDX-License-Identifier: Apache-2.0
//! The sessions that are stored for clients that are away: who has been away
//! longest, which session ends next, which Will is published next, and which
//! session has to go when there is too much.

use crate::limits::SessionLimits;
use std::cmp::Reverse;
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
    /// How much memory the messages in its session take.
    bytes: usize,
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
    /// The sum of [`Leave::bytes`].
    bytes: usize,
}

impl Away {
    /// `client_id` has left. Its session ends at `end`, and the messages in it
    /// take `bytes` of memory.
    pub fn insert(&mut self, client_id: &str, end: Option<Instant>, bytes: usize) {
        self.insert_as(self.last + 1, client_id, end, bytes);
    }

    /// [`Self::insert`], for a client that is known to have left as `number`.
    /// Nobody who is away has that number.
    pub fn insert_as(&mut self, number: u64, client_id: &str, end: Option<Instant>, bytes: usize) {
        self.remove(client_id);
        self.last = self.last.max(number);
        let leave = Leave {
            number,
            end,
            will: None,
            bytes,
        };
        self.bytes += bytes;
        self.order.insert(leave.number, client_id.to_owned());
        self.due.extend(leave.due());
        self.clients.insert(client_id.to_owned(), leave);
    }

    /// `client_id` is back, or its session has ended.
    pub fn remove(&mut self, client_id: &str) {
        if let Some(leave) = self.clients.remove(client_id) {
            self.bytes -= leave.bytes;
            self.order.remove(&leave.number);
            if let Some(due) = leave.due() {
                self.due.remove(&due);
            }
        }
    }

    /// The messages in the session of `client_id` take `bytes` now. Nothing
    /// changes for a client that is not away.
    pub fn set_bytes(&mut self, client_id: &str, bytes: usize) {
        if let Some(leave) = self.clients.get_mut(client_id) {
            self.bytes -= leave.bytes;
            self.bytes += bytes;
            leave.bytes = bytes;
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

    /// Which one `client_id` was to leave and when its session ends, `None` when
    /// it is not away.
    pub fn leave(&self, client_id: &str) -> Option<(u64, Option<Instant>)> {
        let leave = self.clients.get(client_id)?;
        Some((leave.number, leave.end))
    }

    /// Until when the Will of `client_id` is held back, if it is.
    pub fn will_moment(&self, client_id: &str) -> Option<Instant> {
        self.clients.get(client_id)?.will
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

    /// The client whose session has to go when more is stored than `limits`
    /// allow; `None` when it is not.
    ///
    /// When there are too many sessions, it is the one that has been away
    /// longest: it is the least likely to come back. When the messages in them
    /// take too much memory, it is the one whose session takes the most, and of
    /// two the one that has been away longer. A client that is subscribed to
    /// everything and stays away is in nobody's way then, and the lamps of a
    /// home, for which a few messages wait, keep theirs.
    pub fn surplus(&self, limits: &SessionLimits) -> Option<&str> {
        if self.clients.len() > limits.max_stored_sessions.max(1) {
            return self.clients().next();
        }
        if self.bytes <= limits.max_stored_bytes {
            return None;
        }
        let takes = |leave: &Leave| (leave.bytes, Reverse(leave.number));
        let clients = self.clients.iter();
        let most = clients.max_by_key(|(_, leave)| takes(leave));
        most.map(|(client_id, _)| client_id.as_str())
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

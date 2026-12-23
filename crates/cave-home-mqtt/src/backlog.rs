// SPDX-License-Identifier: Apache-2.0
//! Messages that wait for a client, and which of them goes first when there are
//! too many.
//!
//! A client can be slower than what is published for it, or away, and then its
//! messages wait: in its session ([`Outgoing`](crate::broker::outgoing::Outgoing))
//! when it is one on the network, at `QoS` 1 and 2, and in its mailbox when it
//! is a client inside the process. Both have limits, and at the limit messages
//! are dropped.
//!
//! # What is dropped
//!
//! A message whose time is over does not wait any longer
//! ([`Backlog::drop_expired`]). What is dropped to make room is worth
//! something.
//!
//! Most of what devices publish are states: a lamp is on, a room has 21.5
//! degrees. Of a state the last message counts and the ones before it do
//! not. When a message does not fit, others make room for it:
//!
//! 1. those for which a newer one on the same topic waits, the oldest first;
//! 2. when none of these is left, the oldest of all.
//!
//! As long as the last message of every topic fits, it is therefore handed
//! out, however busy other topics are: a lamp that comes back after an hour is
//! told its last brightness and also the scene that was set just once.
//! Dropping simply the oldest would let a meter that reports every second push
//! out the one message of a door that was opened. Keeping only the last message
//! of every topic at any time would lose one of two presses of a button in a
//! row, although there is room for both.
//!
//! What is left is in the order in which it came.
//!
//! Finding the message to drop takes a time that grows with the logarithm
//! of what waits: the broker does it for every message while a client is
//! stuck.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;
use std::time::Instant;

/// What waits in a [`Backlog`].
pub trait Waits {
    /// The topic the message was published on.
    fn topic(&self) -> &str;

    /// When its time is over, `None` when it may wait for any time.
    fn expires(&self) -> Option<Instant> {
        None
    }
}

/// A message that waits, and what it has been counted as.
#[derive(Debug)]
struct Waiting<T> {
    message: T,
    bytes: usize,
}

/// The messages that wait for one client, in the order in which they came. A
/// message is known by its number: they are numbered in that order.
#[derive(Debug)]
pub struct Backlog<T> {
    waiting: BTreeMap<u64, Waiting<T>>,
    /// The newest waiting message of every topic.
    newest: BTreeMap<String, u64>,
    /// The waiting messages for which a newer one on the same topic waits.
    replaced: BTreeSet<u64>,
    /// The waiting messages whose time is limited, and when it is over.
    expiring: BTreeSet<(Instant, u64)>,
    /// The number of the next message.
    next: u64,
    /// The memory count of all waiting messages.
    bytes: usize,
}

impl<T> Backlog<T> {
    /// The place of a message in the first three collections, whatever its
    /// topic and its payload.
    ///
    /// They are B-trees. A node has room for eleven entries and is at least
    /// five full, so an entry takes up to 2.2 times its size. With the nodes
    /// above the lowest ones and what the allocator adds to each, it is less
    /// than three times the size of the three entries together.
    pub const PLACE: usize =
        3 * (size_of::<(u64, Waiting<T>)>() + size_of::<(String, u64)>() + size_of::<u64>());

    /// The place in the fourth one, for a message whose time is limited.
    pub const PLACE_EXPIRING: usize = 3 * size_of::<(Instant, u64)>();

    /// Nothing waits.
    pub const EMPTY: Self = Self {
        waiting: BTreeMap::new(),
        newest: BTreeMap::new(),
        replaced: BTreeSet::new(),
        expiring: BTreeSet::new(),
        next: 0,
        bytes: 0,
    };

    /// How many messages wait.
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    /// The memory count of the messages that wait.
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// The first message.
    pub fn front(&self) -> Option<&T> {
        self.waiting.values().next().map(|first| &first.message)
    }
}

impl<T> Default for Backlog<T> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<T: Waits> Backlog<T> {
    /// Put `message` behind the others. `bytes` is what it is counted as while
    /// it waits: at least [`Self::PLACE`] (and [`Self::PLACE_EXPIRING`]), the
    /// buffer of its topic name twice (the message has it, and the index of the
    /// topics), and its other buffers. Returns its number.
    pub fn push(&mut self, message: T, bytes: usize) -> u64 {
        let number = self.next;
        self.next += 1;
        if let Some(older) = self.newest.insert(message.topic().to_owned(), number) {
            self.replaced.insert(older);
        }
        self.expiring
            .extend(message.expires().map(|expires| (expires, number)));
        self.bytes = self.bytes.saturating_add(bytes);
        self.waiting.insert(number, Waiting { message, bytes });
        number
    }

    /// Give the next message that is [pushed](Self::push) `number`, or a greater
    /// one if there has been one with that number.
    pub fn go_on_at(&mut self, number: u64) {
        self.next = self.next.max(number);
    }

    /// The message with this number.
    pub fn get(&self, number: u64) -> Option<&T> {
        Some(&self.waiting.get(&number)?.message)
    }

    /// The numbers of all messages.
    pub fn numbers(&self) -> impl Iterator<Item = u64> + '_ {
        self.waiting.keys().copied()
    }

    /// Take out the first message, with its number.
    pub fn pop(&mut self) -> Option<(u64, T)> {
        let first = self.waiting.keys().next().copied()?;
        Some((first, self.remove(first)?))
    }

    /// Drop one message to make room, the first in the order at the top of this
    /// module. Returns its number and the message, and the message that came
    /// after it if one is left.
    pub fn drop_one(&mut self) -> Option<(u64, T, Option<&mut T>)> {
        let oldest = || self.waiting.keys().next().copied();
        let number = self.replaced.first().copied().or_else(oldest)?;
        let dropped = self.remove(number)?;
        let behind = self.waiting.range_mut(number..).next();
        let behind = behind.map(|(_, waiting)| &mut waiting.message);
        Some((number, dropped, behind))
    }

    /// Take out the messages for which `keep` is not true. Returns their
    /// numbers.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) -> Vec<u64> {
        let entries = self.waiting.iter();
        let gone: Vec<u64> = entries
            .filter(|(_, waiting)| !keep(&waiting.message))
            .map(|(&number, _)| number)
            .collect();
        for &number in &gone {
            self.remove(number);
        }
        gone
    }

    /// Drop the messages whose time is over at `now`. Returns their numbers.
    pub fn drop_expired(&mut self, now: Instant) -> Vec<u64> {
        let mut gone = Vec::new();
        while let Some(&(expires, number)) = self.expiring.first() {
            if expires > now {
                break;
            }
            self.remove(number);
            gone.push(number);
        }
        gone
    }

    /// Take out the message with this number.
    fn remove(&mut self, number: u64) -> Option<T> {
        let Waiting { message, bytes } = self.waiting.remove(&number)?;
        self.bytes = self.bytes.saturating_sub(bytes);
        self.replaced.remove(&number);
        if let Some(expires) = message.expires() {
            self.expiring.remove(&(expires, number));
        }
        if self.newest.get(message.topic()) == Some(&number) {
            self.newest.remove(message.topic());
        }
        Some(message)
    }
}

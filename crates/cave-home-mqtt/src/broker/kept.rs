// SPDX-License-Identifier: Apache-2.0
//! What outlives the process: the values that go to a place on disk and come
//! back from it.
//!
//! The broker writes nothing itself. Once it has been told that somebody keeps
//! what it knows ([`Broker::restore`](super::Broker::restore)), it remembers
//! which parts of that have changed, and hands them out as [`Change`]s
//! ([`Broker::take_changes`](super::Broker::take_changes)). Whoever takes them
//! applies one after the other to what there is already, and has a [`Kept`]:
//! everything a broker needs to go on where the other one has ended.
//!
//! Only what has changed is remembered, not how often. A topic that has had
//! sixty messages since the last time is one change, with the last message.
//!
//! # What is kept
//!
//! * The retained messages, with their properties.
//! * The sessions that outlast their connection (5.0 §3.1.2.11.2, 3.1.1
//!   §3.1.2.4): the user, the subscriptions, the messages that wait and those
//!   that are under way with their packet identifiers, and the identifiers of
//!   the messages at `QoS` 2 that have come from the client.
//! * The Wills: those that are held back, and those of the clients that are
//!   connected. When the power fails, nobody else knows what is to be said about
//!   a device that does not come back (5.0 and 3.1.1 §3.1.2.5 let a server
//!   publish them after its next start).
//!
//! A session that ends with its connection is not kept, and neither are the
//! clients inside the process.
//!
//! # Time
//!
//! Inside the broker a moment is an [`Instant`], which means nothing to another
//! process. Here it is a time by the calendar, in milliseconds since 1970
//! ([`Clock`]).

use crate::v5::packet::{PublishV5, SubscriptionV5, Will};
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One moment on two clocks: the one that only goes forward, and the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub now: Instant,
    /// Milliseconds since the beginning of 1970, UTC.
    pub calendar: u64,
}

impl Clock {
    /// `now`, which is `calendar` by the calendar. A calendar that stands before
    /// 1970 is taken as 1970.
    #[must_use]
    pub fn at(now: Instant, calendar: SystemTime) -> Self {
        let since = calendar.duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            now,
            calendar: u64::try_from(since.as_millis()).unwrap_or(u64::MAX),
        }
    }

    /// When it is `moment` by the calendar.
    pub(super) fn date(&self, moment: Instant) -> u64 {
        let ahead = moment.saturating_duration_since(self.now);
        let behind = self.now.saturating_duration_since(moment);
        let milliseconds = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        self.calendar
            .saturating_add(milliseconds(ahead))
            .saturating_sub(milliseconds(behind))
    }

    /// The moment at which the calendar says `date`: now, when that has passed.
    pub(super) fn moment(&self, date: u64) -> Instant {
        let left = Duration::from_millis(date.saturating_sub(self.calendar));
        self.now.checked_add(left).unwrap_or(self.now)
    }

    /// This moment, if the calendar has not been set back behind `date`, at
    /// which something was written. When it has, nobody knows how much time has
    /// passed, and it is taken as none.
    pub(super) fn not_before(self, date: u64) -> Self {
        Self {
            calendar: self.calendar.max(date),
            ..self
        }
    }
}

/// How soon a change is to be on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressing {
    /// It is replaced by the next one of its kind before long, or the client can
    /// put it right: the next value of a topic, the acknowledgements of a client
    /// that is connected.
    Later,
    /// It is said once and not again: the first message of a topic, a
    /// subscription, a message for a client that is away.
    Soon,
}

/// A message that is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptMessage {
    /// Without a packet identifier. Its Message Expiry Interval is the one it
    /// was published with, or what was left of that when it was sent;
    /// [`Self::expires`] is what counts.
    pub message: PublishV5,
    /// When its time is over, by the calendar.
    pub expires: Option<u64>,
}

/// What a session is, apart from the messages in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSession {
    pub username: Option<String>,
    /// The Session Expiry Interval in seconds.
    pub expiry_secs: u32,
    pub subscriptions: Vec<SubscriptionV5>,
}

/// That a client is away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptLeave {
    /// Clients that left later have a greater number.
    pub number: u64,
    /// When the session ends, by the calendar; `None` when it has no end.
    pub end: Option<u64>,
}

/// How far the exchanges of a session have come.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptProgress {
    /// `None` while the client is connected.
    pub leave: Option<KeptLeave>,
    /// The packet identifier that was given out last.
    pub last_id: u16,
    /// The messages that have been sent and are not acknowledged: their number
    /// and packet identifier, in the order they were sent.
    pub under_way: Vec<(u64, u16)>,
    /// The packet identifiers whose PUBCOMP is outstanding, in order.
    pub released: Vec<u16>,
    /// The packet identifiers of the messages at `QoS` 2 that have come from the
    /// client and that it has not released, in ascending order.
    pub received: Vec<u16>,
}

/// A Will that is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptWill {
    pub will: Will,
    /// Until when it is held back, by the calendar; `None` while its client is
    /// connected.
    pub until: Option<u64>,
}

/// One part of what is kept, as it is from now on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The session of a client has ended, with everything in it. The client may
    /// have a new one, whose changes come behind this.
    Ended { client_id: String },
    /// The retained message of a topic, `None` when it has none any more.
    Retained {
        topic: String,
        message: Option<KeptMessage>,
    },
    /// The Will of a client, `None` when it has none any more.
    Will {
        client_id: String,
        will: Option<KeptWill>,
    },
    Session {
        client_id: String,
        session: KeptSession,
    },
    Progress {
        client_id: String,
        progress: KeptProgress,
    },
    /// The message with this number on its way to a client, `None` when it is
    /// done with.
    Message {
        client_id: String,
        number: u64,
        message: Option<KeptMessage>,
    },
}

/// Some of the changes there are ([`Broker::take_changes`](super::Broker::take_changes)).
#[derive(Debug, Default)]
pub struct Changes {
    pub list: Vec<Change>,
    /// Whether these are all. Otherwise they are only good together with the
    /// next ones, up to the last.
    pub complete: bool,
}

/// The session of one client, with the messages in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptClient {
    pub session: Option<KeptSession>,
    pub progress: KeptProgress,
    /// The messages that are under way and those that wait, by their number.
    pub messages: BTreeMap<u64, KeptMessage>,
}

/// Everything that is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub retained: BTreeMap<String, KeptMessage>,
    pub clients: BTreeMap<String, KeptClient>,
    pub wills: BTreeMap<String, KeptWill>,
    /// When it was written last, by the calendar.
    pub written: u64,
    /// Whether the broker was stopped then. That something has happened since is
    /// possible all the same: the next one may not have been able to write.
    pub stopped: bool,
}

impl Kept {
    /// Apply one change.
    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Ended { client_id } => {
                self.clients.remove(&client_id);
            }
            Change::Retained { topic, message } => put(&mut self.retained, topic, message),
            Change::Will { client_id, will } => put(&mut self.wills, client_id, will),
            Change::Session { client_id, session } => {
                self.clients.entry(client_id).or_default().session = Some(session);
            }
            Change::Progress {
                client_id,
                progress,
            } => self.clients.entry(client_id).or_default().progress = progress,
            Change::Message {
                client_id,
                number,
                message,
            } => put(
                &mut self.clients.entry(client_id).or_default().messages,
                number,
                message,
            ),
        }
    }
}

/// Have `key` stand for `value`, or for nothing.
fn put<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: Option<V>) {
    if let Some(value) = value {
        map.insert(key, value);
    } else {
        map.remove(&key);
    }
}

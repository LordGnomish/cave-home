//! Per-client MQTT session state (§4.1) — clean-room from spec.
//!
//! A session holds a client's subscriptions, the messages at `QoS` 1 and 2 on
//! their way to it ([`Outgoing`]) and the identifiers of those that came from
//! it (§4.3). For a persistent session (§3.1.2.11 Session Expiry Interval >
//! 0) that is also while the client is offline.

use crate::broker::outgoing::Outgoing;
use crate::limits::SessionLimits;
use crate::memory::allocation;
use crate::v5::packet::SubscriptionV5;
use std::collections::HashSet;

/// State retained by the broker for a single client identifier.
#[derive(Debug)]
pub struct Session {
    pub client_id: String,
    pub username: Option<String>,
    /// §3.1.2.11 — seconds the session survives after disconnect.
    pub session_expiry_secs: u32,
    /// Whether a network connection is currently bound to this session, or
    /// the client inside the process it belongs to is there.
    pub connected: bool,
    /// Whether the client lives inside this process
    /// ([`Broker::connect_local`](super::Broker::connect_local)).
    pub local: bool,
    pub subscriptions: Vec<SubscriptionV5>,
    /// The messages at `QoS` 1 and 2 on their way to the client. There are
    /// none for a client inside the process.
    pub outgoing: Outgoing,
    /// `QoS` 2 PUBLISH received from the client; PUBREC sent, awaiting PUBREL.
    pub incoming_qos2: HashSet<u16>,
    /// Those of them that were on disk when the power failed. The client may
    /// have released them since, and used them for something new.
    pub(super) recalled: HashSet<u16>,
    /// Those of them that came on an earlier connection.
    pub(super) earlier: HashSet<u16>,
    /// What the place on disk knows of the session.
    pub(super) noted: Noted,
}

/// What the place on disk knows of a session, apart from the messages in it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Noted {
    /// There is something of it there.
    pub any: bool,
    /// The user, the interval and the subscriptions are there as they are now.
    pub session: bool,
    /// So is what has come from the client, and whether it is away.
    pub progress: bool,
}

impl Session {
    #[must_use]
    pub fn new(client_id: String, session_expiry_secs: u32) -> Self {
        Self {
            client_id,
            username: None,
            session_expiry_secs,
            connected: false,
            local: false,
            subscriptions: Vec::new(),
            outgoing: Outgoing::default(),
            incoming_qos2: HashSet::new(),
            recalled: HashSet::new(),
            earlier: HashSet::new(),
            noted: Noted::default(),
        }
    }

    /// Whether the session outlasts its connection (§3.1.2.11.2).
    pub(super) const fn is_kept(&self) -> bool {
        self.session_expiry_secs != 0 && !self.local
    }

    /// Whether the session may have a subscription to `filter`: it has one
    /// already, or it is within `limits` with one more. There is no limit for a
    /// client inside the process.
    #[must_use]
    pub fn has_room_for(&self, filter: &str, limits: &SessionLimits) -> bool {
        let memory = |filter: &str| size_of::<SubscriptionV5>() + allocation(filter.len());
        let has_it = |sub: &SubscriptionV5| sub.topic_filter == filter;
        let all = self.subscriptions.iter();
        let together: usize = all.map(|sub| memory(&sub.topic_filter)).sum();
        self.local
            || self.subscriptions.len() < limits.max_subscriptions
                && together + memory(filter) <= limits.max_subscription_bytes
            || self.subscriptions.iter().any(has_it)
    }

    /// Add or replace a subscription by topic filter. Returns `true` if a
    /// subscription for the same filter already existed (§3.8.4).
    pub fn add_subscription(&mut self, sub: SubscriptionV5) -> bool {
        if let Some(existing) = self
            .subscriptions
            .iter_mut()
            .find(|s| s.topic_filter == sub.topic_filter)
        {
            self.noted.session &= *existing == sub;
            *existing = sub;
            true
        } else {
            self.noted.session = false;
            self.subscriptions.push(sub);
            false
        }
    }

    /// Remove a subscription by topic filter. Returns `true` if one was
    /// present (drives the UNSUBACK reason code, §3.11.3).
    pub fn remove_subscription(&mut self, filter: &str) -> bool {
        let before = self.subscriptions.len();
        self.subscriptions.retain(|s| s.topic_filter != filter);
        let was_there = self.subscriptions.len() != before;
        self.noted.session &= !was_there;
        was_there
    }
}

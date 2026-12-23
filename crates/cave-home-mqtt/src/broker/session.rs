//! Per-client MQTT session state (§4.1) — clean-room from spec.
//!
//! A session holds a client's subscriptions, the messages at `QoS` 1 and 2 on
//! their way to it ([`Outgoing`]) and the identifiers of those that came from
//! it (§4.3). For a persistent session (§3.1.2.11 Session Expiry Interval >
//! 0) that is also while the client is offline.

use crate::broker::outgoing::Outgoing;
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
        }
    }

    /// Add or replace a subscription by topic filter. Returns `true` if a
    /// subscription for the same filter already existed (§3.8.4).
    pub fn add_subscription(&mut self, sub: SubscriptionV5) -> bool {
        if let Some(existing) = self
            .subscriptions
            .iter_mut()
            .find(|s| s.topic_filter == sub.topic_filter)
        {
            *existing = sub;
            true
        } else {
            self.subscriptions.push(sub);
            false
        }
    }

    /// Remove a subscription by topic filter. Returns `true` if one was
    /// present (drives the UNSUBACK reason code, §3.11.3).
    pub fn remove_subscription(&mut self, filter: &str) -> bool {
        let before = self.subscriptions.len();
        self.subscriptions.retain(|s| s.topic_filter != filter);
        self.subscriptions.len() != before
    }
}

//! Retained-message store (§3.3.1.3) — clean-room from spec.

use crate::broker::topic::topic_matches;
use crate::packet::QoS;
use crate::v5::property::Property;
use bytes::Bytes;
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

/// A message retained against a topic (§3.3.1.3): the last PUBLISH on a
/// topic that had RETAIN set is kept and delivered to new subscribers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetainedMessage {
    pub payload: Bytes,
    pub qos: QoS,
    pub properties: Vec<Property>,
}

/// A message in the store, and when its time is over.
#[derive(Debug)]
struct Stored {
    message: RetainedMessage,
    expires: Option<Instant>,
}

/// Topic → retained message. Keys are exact Topic Names.
#[derive(Debug, Default)]
pub struct RetainedStore {
    map: HashMap<String, Stored>,
    /// The topics of the messages whose time is limited, and when it is over.
    expiring: BTreeSet<(Instant, String)>,
}

impl RetainedStore {
    /// Apply a retained PUBLISH. Per §3.3.1.3 a zero-length payload
    /// removes any retained message for the topic and stores nothing.
    pub fn apply(&mut self, topic: &str, msg: RetainedMessage) {
        self.apply_until(topic, msg, None);
    }

    /// [`Self::apply`], for a message whose time is over at `expires`
    /// (Message Expiry Interval, §3.3.2.3.3).
    pub fn apply_until(&mut self, topic: &str, message: RetainedMessage, expires: Option<Instant>) {
        self.clear(topic);
        if message.payload.is_empty() {
            return;
        }
        self.expiring
            .extend(expires.map(|expires| (expires, topic.to_owned())));
        self.map
            .insert(topic.to_owned(), Stored { message, expires });
    }

    /// Explicitly clear a topic's retained message.
    pub fn clear(&mut self, topic: &str) {
        if let Some(expires) = self.map.remove(topic).and_then(|stored| stored.expires) {
            self.expiring.remove(&(expires, topic.to_owned()));
        }
    }

    /// Discard the messages whose time is over at `now`: "If the current
    /// retained message for a Topic expires, it is discarded and there will be
    /// no retained message for that topic" (§3.3.1.3).
    pub fn drop_expired(&mut self, now: Instant) {
        while self.next_expiry().is_some_and(|expires| expires <= now) {
            if let Some((_, topic)) = self.expiring.pop_first() {
                self.map.remove(&topic);
            }
        }
    }

    /// When the time of the next message is over, `None` when no message has a
    /// limit.
    #[must_use]
    pub fn next_expiry(&self) -> Option<Instant> {
        self.expiring.first().map(|(expires, _)| *expires)
    }

    /// When the time of the message on `topic` is over, `None` when it has no
    /// limit or there is no message.
    #[must_use]
    pub fn expiry(&self, topic: &str) -> Option<Instant> {
        self.map.get(topic)?.expires
    }

    /// All retained messages whose topic matches `filter` (§3.3.1.3:
    /// delivered when a matching subscription is created).
    #[must_use]
    pub fn matching(&self, filter: &str) -> Vec<(&str, &RetainedMessage)> {
        self.map
            .iter()
            .filter(|(topic, _)| topic_matches(filter, topic))
            .map(|(topic, stored)| (topic.as_str(), &stored.message))
            .collect()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::QoS;
    use bytes::Bytes;

    fn msg(payload: &'static [u8]) -> RetainedMessage {
        RetainedMessage {
            payload: Bytes::from_static(payload),
            qos: QoS::AtLeastOnce,
            properties: vec![],
        }
    }

    #[test]
    fn stored_message_is_returned_for_matching_filter() {
        let mut store = RetainedStore::default();
        store.apply("home/loft/temp", msg(b"21.0"));
        store.apply("home/cellar/temp", msg(b"12.0"));
        let mut hits: Vec<_> = store
            .matching("home/+/temp")
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        hits.sort_unstable();
        assert_eq!(hits, vec!["home/cellar/temp", "home/loft/temp"]);
        assert_eq!(store.len(), 2);
    }

    #[test]
    fn empty_payload_with_retain_clears_the_topic() {
        // §3.3.1.3: a retained PUBLISH with a zero-length payload removes
        // the retained message and is not itself stored.
        let mut store = RetainedStore::default();
        store.apply("home/loft/temp", msg(b"21.0"));
        assert_eq!(store.len(), 1);
        store.apply("home/loft/temp", msg(b""));
        assert_eq!(store.len(), 0);
        assert_eq!(store.matching("home/loft/temp"), []);
    }

    #[test]
    fn messages_expire_in_their_order_and_take_nobody_with_them() {
        let start = Instant::now();
        let at = |seconds| Some(start + std::time::Duration::from_secs(seconds));
        let mut store = RetainedStore::default();
        for (topic, expires) in [
            ("a", at(20)),
            ("b", at(10)),
            ("c", None),
            ("d", at(10)),
            ("e", at(5)),
        ] {
            store.apply_until(topic, msg(b"x"), expires);
        }
        store.clear("e");
        assert_eq!(store.next_expiry(), at(10));
        assert_eq!(store.expiry("a"), at(20));
        assert_eq!((store.expiry("c"), store.expiry("e")), (None, None));
        for (seconds, left, next) in [(9, 4, at(10)), (10, 2, at(20)), (99, 1, None)] {
            if let Some(now) = at(seconds) {
                store.drop_expired(now);
            }
            assert_eq!((store.len(), store.next_expiry()), (left, next));
        }
        assert_eq!(store.matching("#")[0].0, "c");
    }

    #[test]
    fn last_retained_message_wins() {
        let mut store = RetainedStore::default();
        store.apply("a/b", msg(b"first"));
        store.apply("a/b", msg(b"second"));
        let hits = store.matching("a/b");
        assert_eq!(hits.len(), 1);
        assert_eq!(&hits[0].1.payload[..], b"second");
    }
}

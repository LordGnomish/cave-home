//! Retained-message store (§3.3.1.3) — clean-room from spec.
//!
//! # What is kept has a limit
//!
//! A retained message stays until there is another one on its topic, whether
//! or not its publisher comes back, and how many topics there are is up to
//! everybody who publishes. So the store keeps only so many messages, and only
//! so much memory of them ([`RetainedLimits`]). At the limit
//!
//! * a message on a topic that has none is not stored. The devices that are
//!   there already keep their last word, also when one of them thinks up new
//!   topics without end;
//! * a message on a topic that has one takes its place. If it is so much longer
//!   that it does not fit, there is none for the topic any more: the one before
//!   it is not the last one, and would be taken for it.
//!
//! What a topic says changes its length all the time, from 9.9 to 10.0. So that
//! no topic loses its place by that, a sixteenth of the memory is not for
//! messages on new ones.
//!
//! A message counts as what it takes while it waits for a client
//! ([`outgoing`]), which is a little more than it takes here. So whatever fits
//! into the store fits into a session with the same limits, and whoever
//! subscribes to everything can be sent all of it.

use crate::broker::kept::{Clock, KeptMessage, Pressing};
use crate::broker::outgoing;
use crate::broker::topic::topic_matches;
use crate::limits::RetainedLimits;
use crate::memory;
use crate::packet::QoS;
use crate::v5::packet::PublishV5;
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

/// The memory `message` counts as on `topic`, in bytes. Both have the topic
/// name, the store and the index of the messages whose time is limited.
pub(super) fn memory_of(topic: &str, message: &RetainedMessage) -> usize {
    outgoing::PLACE_WAITING
        + 2 * memory::allocation(topic.len())
        + memory::binary(&message.payload)
        + memory::properties(&message.properties)
}

/// A message in the store, when its time is over, and what it has been counted
/// as.
#[derive(Debug)]
struct Stored {
    message: RetainedMessage,
    expires: Option<Instant>,
    bytes: usize,
    /// Whether the topic had a message when it was last taken note of for the
    /// place on disk.
    noted: bool,
}

/// What has changed since it was last taken note of for the place on disk
/// ([`RetainedStore::take_message`]).
#[derive(Debug, Default)]
struct News {
    /// The topics that have another message, or none any more. One that had none
    /// then and has none now is not here: nobody knows of it.
    topics: BTreeSet<String>,
    /// How soon it has to be on disk, once somebody has not asked yet.
    pressing: Option<Pressing>,
}

/// Topic → retained message. Keys are exact Topic Names.
#[derive(Debug, Default)]
pub struct RetainedStore {
    map: HashMap<String, Stored>,
    /// The topics of the messages whose time is limited, and when it is over.
    expiring: BTreeSet<(Instant, String)>,
    limits: RetainedLimits,
    /// The memory count of all messages.
    bytes: usize,
    /// [`Self::is_full`].
    full: bool,
    /// `None` when nobody keeps it.
    news: Option<News>,
}

impl RetainedStore {
    /// Set how much is kept at most; without this call it is
    /// [`RetainedLimits::DEFAULT`]. What is stored already stays as it is, also
    /// when it is more than that.
    pub const fn set_limits(&mut self, limits: RetainedLimits) {
        self.limits = limits;
    }

    /// How much is kept at most ([`Self::set_limits`]).
    #[must_use]
    pub const fn limits(&self) -> RetainedLimits {
        self.limits
    }

    /// Apply a retained PUBLISH. Per §3.3.1.3 a zero-length payload
    /// removes any retained message for the topic and stores nothing.
    ///
    /// Returns `false` when there is no room for the message ([module
    /// documentation](self)). The topic has no retained message then.
    pub fn apply(&mut self, topic: &str, msg: RetainedMessage) -> bool {
        self.apply_until(topic, msg, None)
    }

    /// [`Self::apply`], for a message whose time is over at `expires`
    /// (Message Expiry Interval, §3.3.2.3.3).
    pub fn apply_until(
        &mut self,
        topic: &str,
        message: RetainedMessage,
        expires: Option<Instant>,
    ) -> bool {
        if message.payload.is_empty() {
            self.clear(topic);
            return true;
        }
        let bytes = memory_of(topic, &message);
        let before = self.remove(topic);
        let had_one = before.is_some();
        if !self.has_room(bytes, had_one) {
            if let Some(before) = before {
                self.is_gone(topic, before.noted);
            }
            self.full = true;
            return false;
        }
        let news = self.news.as_ref();
        let noted = match before {
            Some(before) => before.noted,
            // It is on the list only if there was one.
            None => news.is_some_and(|news| news.topics.contains(topic)),
        };
        self.insert(topic, message, expires, noted);
        if let Some(news) = &mut self.news {
            news.topics.insert(topic.to_owned());
            let pressing = if had_one {
                Pressing::Later
            } else {
                Pressing::Soon
            };
            news.pressing = news.pressing.max(Some(pressing));
        }
        self.look_whether_half_is_free();
        true
    }

    /// Put `message` on `topic`, which has none.
    fn insert(
        &mut self,
        topic: &str,
        message: RetainedMessage,
        expires: Option<Instant>,
        noted: bool,
    ) {
        let bytes = memory_of(topic, &message);
        self.expiring
            .extend(expires.map(|expires| (expires, topic.to_owned())));
        self.bytes += bytes;
        let stored = Stored {
            message,
            expires,
            bytes,
            noted,
        };
        self.map.insert(topic.to_owned(), stored);
    }

    /// Whether there is room for a message that counts as `bytes`, on a topic
    /// that has just had one or on a new one.
    fn has_room(&self, bytes: usize, had_one: bool) -> bool {
        let RetainedLimits {
            max_messages,
            max_bytes,
        } = self.limits;
        let together = self.bytes.saturating_add(bytes);
        if had_one {
            together <= max_bytes
        } else {
            self.map.len() < max_messages && together <= max_bytes - max_bytes / 16
        }
    }

    /// Explicitly clear a topic's retained message.
    pub fn clear(&mut self, topic: &str) {
        if let Some(stored) = self.remove(topic) {
            self.is_gone(topic, stored.noted);
            self.look_whether_half_is_free();
        }
    }

    /// Discard the messages whose time is over at `now`: "If the current
    /// retained message for a Topic expires, it is discarded and there will be
    /// no retained message for that topic" (§3.3.1.3).
    pub fn drop_expired(&mut self, now: Instant) {
        while self.next_expiry().is_some_and(|expires| expires <= now) {
            if let Some((_, topic)) = self.expiring.pop_first() {
                self.clear(&topic);
            }
        }
    }

    /// Take out the message on `topic` if there is one.
    fn remove(&mut self, topic: &str) -> Option<Stored> {
        let stored = self.map.remove(topic)?;
        self.bytes -= stored.bytes;
        if let Some(expires) = stored.expires {
            self.expiring.remove(&(expires, topic.to_owned()));
        }
        Some(stored)
    }

    /// The message on `topic` has been taken out, and there is no other one.
    /// Whether it had one when it was last taken note of is in `noted`.
    fn is_gone(&mut self, topic: &str, noted: bool) {
        let Some(news) = &mut self.news else {
            return;
        };
        if noted {
            news.topics.insert(topic.to_owned());
            news.pressing = Some(Pressing::Soon);
        } else {
            news.topics.remove(topic);
        }
    }

    // ---- The place on disk -----------------------------------------------

    /// Somebody keeps the messages from now on, and nothing of them is on disk.
    pub(super) fn all_is_new(&mut self) {
        for stored in self.map.values_mut() {
            stored.noted = false;
        }
        self.news = Some(News {
            topics: self.map.keys().cloned().collect(),
            pressing: None,
        });
    }

    /// How soon that has to be on disk which has changed since this was last
    /// asked; `None` when nothing has.
    pub(super) fn take_pressing(&mut self) -> Option<Pressing> {
        self.news.as_mut()?.pressing.take()
    }

    /// Take note of one topic that has another message or none any more, with
    /// `clock` for its expiry.
    pub(super) fn take_message(&mut self, clock: &Clock) -> Option<(String, Option<KeptMessage>)> {
        let topic = self.news.as_mut()?.topics.pop_first()?;
        let stored = self.map.get_mut(&topic);
        let message = stored.map(|stored| {
            stored.noted = true;
            let message = stored.message.clone();
            KeptMessage {
                message: PublishV5 {
                    topic: topic.clone(),
                    qos: message.qos,
                    retain: true,
                    dup: false,
                    packet_id: None,
                    properties: message.properties,
                    payload: message.payload,
                },
                expires: stored.expires.map(|expires| clock.date(expires)),
            }
        });
        Some((topic, message))
    }

    /// Put back the message on `topic` that was taken note of, unless its time
    /// is over or there is another one. It is not asked whether there is room:
    /// there was, and what is stored stays ([`Self::set_limits`]).
    pub(super) fn restore(&mut self, topic: &str, kept: KeptMessage, clock: &Clock) {
        if self.map.contains_key(topic) {
            return;
        }
        if kept.expires.is_some_and(|date| date <= clock.calendar) {
            self.is_gone(topic, true);
            return;
        }
        let message = RetainedMessage {
            payload: kept.message.payload,
            qos: kept.message.qos,
            properties: kept.message.properties,
        };
        let expires = kept.expires.map(|date| clock.moment(date));
        self.insert(topic, message, expires, true);
    }

    /// Whether a message has found no room, and more than half of the store has
    /// been taken ever since. What is said in the log when the store becomes
    /// full is not said again each time a place has been free for a moment.
    #[must_use]
    pub const fn is_full(&self) -> bool {
        self.full
    }

    fn look_whether_half_is_free(&mut self) {
        self.full &=
            self.map.len() > self.limits.max_messages / 2 || self.bytes > self.limits.max_bytes / 2;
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

    /// What a message counts as covers its two places here, in a hash table
    /// that is at least seven sixteenths full and in a B-tree whose nodes are at
    /// least five elevenths full.
    #[test]
    fn a_message_takes_no_more_than_it_counts_as() {
        let entry = size_of::<(String, Stored)>() + 1;
        let expiring = size_of::<(Instant, String)>();
        assert!(3 * (entry + expiring) <= outgoing::PLACE_WAITING);
        let state = RetainedMessage {
            properties: vec![Property::ContentType("text/plain".to_owned())],
            ..msg(b"21.5")
        };
        // 32 bytes on top for each allocation, and a payload has two.
        assert_eq!(
            memory_of("state/lamp", &state),
            outgoing::PLACE_WAITING
                + 2 * (10 + 32)
                + (4 + 64)
                + (size_of::<Property>() + 32)
                + (10 + 32)
        );
    }

    #[test]
    fn a_message_fits_up_to_the_limit_and_not_one_byte_above() {
        let one = memory_of("a", &msg(b"1"));
        let two = memory_of("a", &msg(b"12"));
        assert_eq!(two, one + 1);
        // Of 16 parts, one is for topics that have a message.
        for (max_bytes, new, longer) in [
            (16 * one, true, true),
            (16 * one - 1, true, true),
            (one + one / 15 + 1, true, true),
            (one + one / 15, true, true),
            (one + one / 15 - 1, false, false),
            (two, false, false),
        ] {
            let mut store = RetainedStore::default();
            store.set_limits(RetainedLimits {
                max_messages: 1,
                max_bytes,
            });
            assert_eq!(store.apply("a", msg(b"1")), new, "{max_bytes}");
            assert_eq!(store.apply("a", msg(b"12")), longer, "{max_bytes}");
            assert_eq!(store.len(), usize::from(longer));
        }
        let mut store = RetainedStore::default();
        store.set_limits(RetainedLimits {
            max_messages: 2,
            max_bytes: 32 * one,
        });
        for (topic, there) in [("a", true), ("b", true), ("c", false), ("a", true)] {
            assert_eq!(store.apply(topic, msg(b"1")), there, "{topic}");
        }
        // What is there may grow up to the limit itself.
        store.set_limits(RetainedLimits {
            max_messages: 2,
            max_bytes: two + one,
        });
        assert!(store.apply("a", msg(b"12")));
        assert!(!store.apply("b", msg(b"12")));
        assert_eq!(store.matching("#").len(), 1);
    }

    /// A topic, what its message counts as, and when that expires.
    type Listed = (String, usize, Option<Instant>);

    fn together(list: &[Listed]) -> usize {
        list.iter().map(|(_, bytes, _)| bytes).sum()
    }

    /// Messages of different lengths on twenty topics, some with a limited time,
    /// in an order that is mixed up and always the same, next to a plain list.
    #[test]
    fn whatever_comes_and_goes_the_count_is_right() {
        const LIMITS: RetainedLimits = RetainedLimits {
            max_messages: 12,
            max_bytes: 12_000,
        };
        let half_is_free = |list: &[Listed]| list.len() <= 6 && together(list) <= 6000;
        let mut now = Instant::now();
        let mut store = RetainedStore::default();
        store.set_limits(LIMITS);
        let mut list: Vec<Listed> = Vec::new();
        let mut full = false;
        let mut state: u64 = 2026;
        let mut next = |below: u64| {
            // Knuth's MMIX generator; the high bits are the good ones.
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % below
        };
        let (mut no_place, mut too_large, mut free_again) = (0, 0, 0);
        for step in 0..20_000 {
            now += std::time::Duration::from_millis(next(200));
            store.drop_expired(now);
            list.retain(|(_, _, expires)| expires.is_none_or(|expires| expires > now));
            let was_full = full;
            full &= !half_is_free(&list);

            let topic = format!("t/{}", next(20));
            let length = [0, 0, 1, 10, 100, 500, 900][usize::try_from(next(7)).unwrap_or(0)];
            let message = RetainedMessage {
                payload: Bytes::from(vec![0; length]),
                ..msg(b"")
            };
            let bytes = memory_of(&topic, &message);
            let expires = (next(3) == 0).then(|| now + std::time::Duration::from_secs(2));
            let there = store.apply_until(&topic, message, expires);

            let before = list.len();
            list.retain(|(other, _, _)| *other != topic);
            let had_one = list.len() < before;
            let has_place = had_one || list.len() < LIMITS.max_messages;
            let max_bytes = if had_one { 12_000 } else { 11_250 };
            let fits = together(&list) + bytes <= max_bytes;
            let refused = length > 0 && !(has_place && fits);
            if refused {
                no_place += usize::from(!has_place);
                too_large += usize::from(!fits);
            } else if length > 0 {
                list.push((topic, bytes, expires));
            }
            full = refused || full && !half_is_free(&list);
            free_again += usize::from(was_full && !full);

            assert_eq!(there, !refused, "step {step}");
            assert_eq!((store.len(), store.bytes), (list.len(), together(&list)));
            assert_eq!(store.is_full(), full, "step {step}");
            assert_eq!(
                store.next_expiry(),
                list.iter().filter_map(|(_, _, expires)| *expires).min()
            );
        }
        // All of that has happened, and not only once.
        assert!(
            no_place > 20 && too_large > 20 && free_again > 20,
            "{no_place} {too_large} {free_again}"
        );
        for number in 0..20 {
            store.clear(&format!("t/{number}"));
        }
        assert_eq!((store.len(), store.bytes), (0, 0));
        assert!(!store.is_full());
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

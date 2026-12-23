// SPDX-License-Identifier: Apache-2.0
//! The messages at `QoS` 1 and 2 on their way to one client.
//!
//! A message waits until there is a place for it, and then it is under way
//! until the client has acknowledged it completely (5.0 and 3.1.1 §4.3):
//!
//! | what has happened | what the broker waits for |
//! |---|---|
//! | the PUBLISH has been sent | PUBACK at `QoS` 1, PUBREC at `QoS` 2 |
//! | the PUBREC has come and the PUBREL has been sent | PUBCOMP |
//!
//! A message has its place, and its packet identifier, for all of that time.
//! Both are free again with the PUBACK, the PUBCOMP, or a PUBREC with a Reason
//! Code of 0x80 or greater, with which the client refuses the message (5.0
//! §2.2.1, §4.9). How many places there are is a matter of the network
//! connection: as many as the client takes (Receive Maximum, 5.0
//! §3.1.2.11.3), and no more than the broker wants to have under way
//! ([`SessionLimits::max_in_flight`](crate::limits::SessionLimits)). As no
//! message is sent without a place, and there are never more places than
//! packet identifiers, there is always an identifier for the next one.
//!
//! Messages at `QoS` 0 are not here. They are not acknowledged, and nothing
//! holds them back (5.0 §4.9).
//!
//! # The next connection
//!
//! What is under way when a network connection ends stays under way, and is
//! sent again on the next one, under the same packet identifiers and in the
//! same order (5.0 §4.4 `[MQTT-4.4.0-1]`, §4.6; 3.1.1 §4.4, §4.6). First the
//! PUBREL packets, which nothing holds back; then the PUBLISH packets, with DUP
//! 1 and as there are places for them; then the messages that have waited. A
//! message whose PUBREL is outstanding keeps its place, although a client with
//! a new connection is allowed a full Receive Maximum of PUBLISH packets (5.0
//! §4.9). So the packet identifiers cannot run out over many connections
//! either.
//!
//! As what is under way comes again all at once, there is a limit on its
//! memory too
//! ([`SessionLimits::max_in_flight_bytes`](crate::limits::SessionLimits)): it
//! has to fit into the queue of the new connection. A single message is under
//! way whatever its size.
//!
//! # Too large for the client
//!
//! A message whose packet is larger than the client takes on its present
//! connection (Maximum Packet Size, 5.0 §3.1.2.11.4) is discarded when it would
//! be sent, "as if it had completed sending" it (`[MQTT-3.1.2-25]`).

use crate::memory;
use crate::v5::codec::publish_len;
use crate::v5::packet::PublishV5;
use crate::v5::property::Property;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::mem::size_of;
use std::num::{NonZeroU16, NonZeroU32};

/// What is outstanding for a packet identifier that is in use, and the number
/// of its message in the order in which this began.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// PUBACK or PUBREC, for the PUBLISH.
    Acknowledgement(u64),
    /// PUBCOMP, for the PUBREL.
    Completion(u64),
}

/// A message, and what it has been counted as.
#[derive(Debug)]
struct Kept {
    message: PublishV5,
    bytes: usize,
}

/// The place of a message in the collections of [`Outgoing`], whatever its
/// topic and its payload. None of them takes more than three times the size of
/// its entries: a B-tree node is at least five elevenths full, a hash table
/// seven sixteenths.
const PLACE: usize = 3 * (size_of::<(u64, Kept)>() + size_of::<(u16, Step)>());

impl Kept {
    /// The message as it is kept: with everything it was published with, but
    /// for two properties. A Topic Alias belongs to the network connection of
    /// the publisher (5.0 §3.3.2.3.4), and a Subscription Identifier to the
    /// subscription of a receiver (§3.3.4 `[MQTT-3.3.4-6]`).
    fn new(mut message: PublishV5) -> Self {
        message.properties.retain(|property| {
            !matches!(
                property,
                Property::TopicAlias(_) | Property::SubscriptionIdentifier(_)
            )
        });
        let bytes = PLACE + memory::publish(&message);
        Self { message, bytes }
    }
}

/// What a client takes on its present network connection. It names these
/// numbers in its CONNECT, and they last as long as the connection.
#[derive(Clone, Copy, Debug)]
pub struct Intake {
    /// How many messages may be under way to it.
    pub places: NonZeroU16,
    /// How much memory they may take together, in bytes.
    pub bytes: usize,
    /// How long the packet of a message may be, in bytes; `None` when the
    /// client has not set a limit.
    pub max_packet_size: Option<NonZeroU32>,
}

impl Intake {
    /// Whether the packet of `message` is no longer than the client takes one.
    #[must_use]
    pub fn takes(&self, message: &PublishV5) -> bool {
        self.max_packet_size.is_none_or(|max| {
            u32::try_from(publish_len(message)).is_ok_and(|length| length <= max.get())
        })
    }
}

/// The places on the present network connection, and which of them are taken.
/// They begin anew with every connection (5.0 §4.9).
#[derive(Debug)]
struct Quota {
    intake: Intake,
    /// The PUBLISH packets that have been sent on this connection and are not
    /// acknowledged, and their memory.
    sent: usize,
    sent_bytes: usize,
    /// The number of the first message that has not been sent on this
    /// connection.
    next: u64,
}

impl Quota {
    /// Whether there is room for a message of `bytes` next to the ones that
    /// have been sent. There is for a single one.
    const fn admits(&self, bytes: usize) -> bool {
        self.sent == 0 || self.sent_bytes.saturating_add(bytes) <= self.intake.bytes
    }

    /// The message with this number is sent.
    const fn take(&mut self, number: u64, bytes: usize) {
        self.sent += 1;
        self.sent_bytes = self.sent_bytes.saturating_add(bytes);
        self.next = number + 1;
    }

    /// The message with this number is acknowledged. It may have been sent on
    /// an earlier connection, and not on this one yet.
    const fn free(&mut self, number: u64, bytes: usize) {
        if number < self.next {
            self.sent -= 1;
            self.sent_bytes = self.sent_bytes.saturating_sub(bytes);
        }
    }
}

/// What is on its way to one client ([module documentation](self)).
#[derive(Debug, Default)]
pub struct Outgoing {
    /// The messages that have not been sent yet, the oldest first. They have
    /// no packet identifier.
    waiting: VecDeque<Kept>,
    /// The messages whose PUBLISH has been sent and is not acknowledged, in
    /// the order they were sent.
    sent: BTreeMap<u64, Kept>,
    /// The packet identifiers whose PUBREL has been sent and is not
    /// acknowledged, in the order of the PUBREC packets.
    released: BTreeMap<u64, u16>,
    /// The packet identifiers in use: those of `sent` and of `released`.
    under_way: HashMap<u16, Step>,
    /// The packet identifier that was given out last.
    last_id: u16,
    /// The number that was given out last, for the order of `sent` and
    /// `released`.
    last_number: u64,
    /// `None` while the client is away.
    quota: Option<Quota>,
}

impl Outgoing {
    /// How many messages wait to be sent.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// How many messages have been sent and not completely acknowledged.
    #[must_use]
    pub fn under_way(&self) -> usize {
        self.under_way.len()
    }

    /// The client has a network connection, on which it takes what `intake`
    /// says.
    pub const fn connect(&mut self, intake: Intake) {
        self.quota = Some(Quota {
            intake,
            sent: 0,
            sent_bytes: 0,
            next: 0,
        });
    }

    /// The network connection has ended. Nothing is sent until the next one.
    pub const fn disconnect(&mut self) {
        self.quota = None;
    }

    /// Whether the packet of `message` is no longer than the client takes one on
    /// its present connection.
    #[must_use]
    pub fn takes(&self, message: &PublishV5) -> bool {
        let quota = self.quota.as_ref();
        quota.is_none_or(|quota| quota.intake.takes(message))
    }

    /// The packet identifiers whose PUBREL is outstanding, in the order in
    /// which the PUBREL packets were sent. They are the first ones to be sent
    /// again on a new connection.
    pub fn released(&self) -> impl Iterator<Item = u16> + '_ {
        self.released.values().copied()
    }

    /// Put `message` behind the others. When it is sent is up to
    /// [`Self::next_message`].
    pub fn push(&mut self, message: PublishV5) {
        self.waiting.push_back(Kept::new(message));
    }

    /// The next PUBLISH to be sent, with its packet identifier. `None` when
    /// every place is taken, when there is nothing to be sent, or while the
    /// client is away.
    ///
    /// Whoever asks sends what is returned: it is under way from here on.
    pub fn next_message(&mut self) -> Option<PublishV5> {
        let quota = self.quota.as_ref()?;
        if quota.sent + self.released.len() >= usize::from(quota.intake.places.get()) {
            return None;
        }
        self.discard_what_is_too_large();
        // What was sent on an earlier connection comes first.
        let quota = self.quota.as_mut()?;
        if let Some((&number, kept)) = self.sent.range(quota.next..).next() {
            if !quota.admits(kept.bytes) {
                return None;
            }
            quota.take(number, kept.bytes);
            return Some(PublishV5 {
                dup: true,
                ..kept.message.clone()
            });
        }
        if !quota.admits(self.waiting.front()?.bytes) {
            return None;
        }
        // There is one: fewer than all places are in use, 65 535 at most.
        let packet_id = self.next_id()?;
        let number = self.next_number();
        let mut kept = self.waiting.pop_front()?;
        kept.message.packet_id = Some(packet_id);
        if let Some(quota) = &mut self.quota {
            quota.take(number, kept.bytes);
        }
        let message = kept.message.clone();
        self.under_way
            .insert(packet_id, Step::Acknowledgement(number));
        self.sent.insert(number, kept);
        Some(message)
    }

    /// Discard the messages the client does not take, as far as they are the
    /// next ones to be sent.
    fn discard_what_is_too_large(&mut self) {
        let Some(Quota { intake, next, .. }) = self.quota else {
            return;
        };
        while let Some((&number, kept)) = self.sent.range(next..).next() {
            if intake.takes(&kept.message) {
                return;
            }
            if let Some(packet_id) = kept.message.packet_id {
                self.under_way.remove(&packet_id);
            }
            self.sent.remove(&number);
        }
        while let Some(kept) = self.waiting.front() {
            if intake.takes(&kept.message) {
                return;
            }
            self.waiting.pop_front();
        }
    }

    /// The client has sent PUBACK: the message is done with.
    pub fn acknowledged(&mut self, packet_id: u16) {
        if let Some(&Step::Acknowledgement(number)) = self.under_way.get(&packet_id) {
            self.under_way.remove(&packet_id);
            self.forget(number);
        }
    }

    /// The client has sent PUBREC. When it has `accepted` the message, the
    /// broker answers with PUBREL and the PUBCOMP is outstanding. Otherwise,
    /// with a Reason Code of 0x80 or greater, the message is done with (5.0
    /// §4.4 `[MQTT-4.4.0-2]`).
    ///
    /// Nothing changes for an identifier that is not in use, or when a PUBREC
    /// is repeated.
    pub fn received(&mut self, packet_id: u16, accepted: bool) {
        let Some(&step) = self.under_way.get(&packet_id) else {
            return;
        };
        match step {
            Step::Acknowledgement(number) => {
                self.forget(number);
                if accepted {
                    let number = self.next_number();
                    self.released.insert(number, packet_id);
                    self.under_way.insert(packet_id, Step::Completion(number));
                } else {
                    self.under_way.remove(&packet_id);
                }
            }
            Step::Completion(_) if accepted => {}
            Step::Completion(_) => self.completed(packet_id),
        }
    }

    /// The client has sent PUBCOMP: the message is done with. A PUBCOMP
    /// without a PUBREC before it ends nothing.
    pub fn completed(&mut self, packet_id: u16) {
        if let Some(&Step::Completion(number)) = self.under_way.get(&packet_id) {
            self.under_way.remove(&packet_id);
            self.released.remove(&number);
        }
    }

    /// The PUBLISH with this number is acknowledged, and is not sent again.
    fn forget(&mut self, number: u64) {
        if let (Some(kept), Some(quota)) = (self.sent.remove(&number), &mut self.quota) {
            quota.free(number, kept.bytes);
        }
    }

    const fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// The next packet identifier that is not in use, `None` when all 65 535
    /// are (5.0 §2.2.1 `[MQTT-2.2.1-4]`). They are given out in turn, beginning
    /// again at 1 after the last one, and each is looked at once.
    pub fn next_id(&mut self) -> Option<u16> {
        (0..u16::MAX).find_map(|_| {
            self.last_id = self.last_id.checked_add(1).unwrap_or(1);
            (!self.under_way.contains_key(&self.last_id)).then_some(self.last_id)
        })
    }
}

#[cfg(test)]
mod tests {
    //! The packet identifiers. What is sent when is in `tests/sessions`.

    use super::{Intake, Outgoing};
    use crate::packet::QoS;
    use crate::v5::packet::PublishV5;
    use bytes::Bytes;
    use std::num::NonZeroU16;

    /// Everything a packet identifier can be is under way.
    fn full() -> Outgoing {
        let mut outgoing = Outgoing::default();
        outgoing.connect(Intake {
            places: NonZeroU16::MAX,
            bytes: usize::MAX,
            max_packet_size: None,
        });
        for _ in 0..70_000 {
            outgoing.push(PublishV5 {
                topic: "t".to_owned(),
                qos: QoS::AtLeastOnce,
                retain: false,
                dup: false,
                packet_id: None,
                properties: vec![],
                payload: Bytes::new(),
            });
        }
        let given: Vec<Option<u16>> = std::iter::from_fn(|| outgoing.next_message())
            .map(|message| message.packet_id)
            .collect();
        assert!(given.into_iter().eq((1..=u16::MAX).map(Some)));
        outgoing
    }

    #[test]
    fn when_every_packet_identifier_is_in_use_there_is_none() {
        let mut outgoing = full();
        assert_eq!(outgoing.under_way(), 65_535);
        assert_eq!(outgoing.waiting(), 70_000 - 65_535);
        assert_eq!(outgoing.next_id(), None);
        // However often one asks.
        assert_eq!(outgoing.next_id(), None);
        assert_eq!(outgoing.next_message(), None);
    }

    #[test]
    fn the_only_free_packet_identifier_is_found_wherever_it_is() {
        for free in [1, 2, 40_000, u16::MAX - 1, u16::MAX] {
            let mut outgoing = full();
            outgoing.acknowledged(free);
            assert_eq!(outgoing.next_id(), Some(free));
            let next = outgoing.next_message();
            assert_eq!(next.and_then(|message| message.packet_id), Some(free));
            assert_eq!(outgoing.next_id(), None);
        }
    }
}

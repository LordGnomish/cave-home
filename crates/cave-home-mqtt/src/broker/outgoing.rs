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

use crate::v5::packet::PublishV5;
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU16;

/// What is outstanding for a packet identifier that is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// PUBACK or PUBREC, for the PUBLISH.
    Acknowledgement,
    /// PUBCOMP, for the PUBREL.
    Completion,
}

/// What is on its way to one client ([module documentation](self)).
#[derive(Debug, Default)]
pub struct Outgoing {
    /// The messages that have not been sent yet, the oldest first. They have
    /// no packet identifier.
    waiting: VecDeque<PublishV5>,
    /// The packet identifiers in use: one for every message under way.
    under_way: HashMap<u16, Step>,
    /// The packet identifier that was given out last.
    last_packet_id: u16,
    /// How many messages may be under way on the present network connection.
    /// 0 while there is none.
    places: usize,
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

    /// The client has a network connection on which it takes this many
    /// messages at a time.
    pub fn connect(&mut self, places: NonZeroU16) {
        self.places = usize::from(places.get());
        self.under_way.clear();
    }

    /// The network connection has ended. Nothing is sent until the next one.
    pub const fn disconnect(&mut self) {
        self.places = 0;
    }

    /// Put `message` behind the others. When it is sent is up to
    /// [`Self::next_message`].
    pub fn push(&mut self, message: PublishV5) {
        self.waiting.push_back(message);
    }

    /// The next PUBLISH to be sent, with its packet identifier. `None` when
    /// every place is taken, when nothing waits, or while the client is away.
    ///
    /// Whoever asks sends what is returned: it is under way from here on.
    pub fn next_message(&mut self) -> Option<PublishV5> {
        if self.waiting.is_empty() || self.under_way.len() >= self.places {
            return None;
        }
        // There is one: fewer than `places` are in use, 65 535 at most.
        let packet_id = self.next_id()?;
        let message = self.waiting.pop_front()?;
        self.under_way.insert(packet_id, Step::Acknowledgement);
        Some(PublishV5 {
            packet_id: Some(packet_id),
            ..message
        })
    }

    /// The client has sent PUBACK: the message is done with.
    pub fn acknowledged(&mut self, packet_id: u16) {
        self.finish(packet_id, Step::Acknowledgement);
    }

    /// The client has sent PUBREC. When it has `accepted` the message, the
    /// broker answers with PUBREL and the PUBCOMP is outstanding. Otherwise,
    /// with a Reason Code of 0x80 or greater, the message is done with (5.0
    /// §4.4 `[MQTT-4.4.0-2]`).
    ///
    /// Nothing changes for an identifier that is not in use.
    pub fn received(&mut self, packet_id: u16, accepted: bool) {
        if !accepted {
            self.under_way.remove(&packet_id);
        } else if let Some(step) = self.under_way.get_mut(&packet_id) {
            *step = Step::Completion;
        }
    }

    /// The client has sent PUBCOMP: the message is done with. A PUBCOMP
    /// without a PUBREC before it ends nothing.
    pub fn completed(&mut self, packet_id: u16) {
        self.finish(packet_id, Step::Completion);
    }

    /// Free the packet identifier if `step` is what was outstanding for it.
    fn finish(&mut self, packet_id: u16, step: Step) {
        if self.under_way.get(&packet_id) == Some(&step) {
            self.under_way.remove(&packet_id);
        }
    }

    /// The next packet identifier that is not in use, `None` when all 65 535
    /// are (5.0 §2.2.1 `[MQTT-2.2.1-4]`). They are given out in turn, beginning
    /// again at 1 after the last one, and each is looked at once.
    pub fn next_id(&mut self) -> Option<u16> {
        (0..u16::MAX).find_map(|_| {
            self.last_packet_id = self.last_packet_id.checked_add(1).unwrap_or(1);
            let free = !self.under_way.contains_key(&self.last_packet_id);
            free.then_some(self.last_packet_id)
        })
    }
}

#[cfg(test)]
mod tests {
    //! The packet identifiers. What is sent when is in `tests/sessions`.

    use super::Outgoing;
    use crate::packet::QoS;
    use crate::v5::packet::PublishV5;
    use bytes::Bytes;
    use std::num::NonZeroU16;

    /// Everything a packet identifier can be is under way.
    fn full() -> Outgoing {
        let mut outgoing = Outgoing::default();
        outgoing.connect(NonZeroU16::MAX);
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

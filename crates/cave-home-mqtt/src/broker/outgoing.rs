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
//! # What waits has a limit
//!
//! Only so many messages wait, and take only so much memory together
//! ([`SessionLimits`]), whether the client is away or slower than what is
//! published for it. At the limit messages are dropped:
//!
//! 1. first those for which a newer one on the same topic waits, the oldest of
//!    them first;
//! 2. when none of these is left, the oldest of all.
//!
//! Most of what devices publish and are told are states, and of a state the
//! last message counts. A lamp that comes back after an hour gets the last
//! brightness it was told, and also the scene that was set just once, however
//! often the brightness has changed since. The newest message is never the one
//! to go, so a single one waits whatever its size. What is under way stays. What
//! arrives, arrives in order (§4.6).
//!
//! # Too late
//!
//! A message whose Message Expiry Interval has passed (5.0 §3.3.2.3.3) does not
//! wait any longer and takes nobody's room. Once a message has been sent, that
//! does not matter any more: it is sent again however old it is
//! (`[MQTT-4.3.3-7]`), and says that none of its time is left.
//!
//! # Too large for the client
//!
//! A message whose packet is larger than the client takes on its present
//! connection (Maximum Packet Size, 5.0 §3.1.2.11.4) is discarded when it would
//! be sent, "as if it had completed sending" it (`[MQTT-3.1.2-25]`).

use crate::backlog::{Backlog, Waits};
use crate::broker::expiry::set_time_left;
use crate::broker::kept::{Clock, KeptMessage, KeptProgress, Pressing};
use crate::limits::SessionLimits;
use crate::memory;
use crate::v5::codec::publish_len;
use crate::v5::packet::PublishV5;
use crate::v5::property::Property;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::mem::size_of;
use std::num::{NonZeroU16, NonZeroU32};
use std::time::Instant;

/// What is outstanding for a packet identifier that is in use.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// PUBACK or PUBREC, for the PUBLISH of the message with this number.
    Acknowledgement(u64),
    /// PUBCOMP, for the PUBREL; they are numbered in the order of the PUBREC
    /// packets.
    Completion(u64),
}

/// A message that waits, and when its time is over.
#[derive(Debug)]
struct Waiting {
    message: PublishV5,
    expires: Option<Instant>,
}

impl Waits for Waiting {
    fn topic(&self) -> &str {
        &self.message.topic
    }

    fn expires(&self) -> Option<Instant> {
        self.expires
    }
}

/// A message that is under way, when its time is over, and what it has been
/// counted as.
#[derive(Debug)]
struct Sent {
    message: PublishV5,
    expires: Option<Instant>,
    bytes: usize,
}

/// The place of a message that is under way in the collections of
/// [`Outgoing`], whatever its topic and its payload. None of them takes more
/// than three times the size of its entries: a B-tree node is at least five
/// elevenths full, a hash table seven sixteenths.
const PLACE: usize = 3 * (size_of::<(u64, Sent)>() + size_of::<(u16, Step)>());

/// The memory `message` takes while it is under way, in bytes.
fn memory_under_way(message: &PublishV5) -> usize {
    PLACE + memory::publish(message)
}

/// The place of a message that waits, in the same way.
pub(super) const PLACE_WAITING: usize =
    Backlog::<Waiting>::PLACE + Backlog::<Waiting>::PLACE_EXPIRING;

/// The memory `message` takes while it waits, in bytes. Its topic is there
/// twice.
fn memory_waiting(message: &PublishV5) -> usize {
    PLACE_WAITING + memory::text(&message.topic) + memory::publish(message)
}

/// So much further on the packet identifiers begin after a start: 65 536 divided
/// by the golden ratio. So also the starts that follow end up far from each other
/// and from the first one, where half a round would be back after two.
const FURTHER: u16 = 40_503;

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

/// What has changed since it was last taken note of for the place on disk
/// ([`Outgoing::take_message`]).
#[derive(Debug, Default)]
struct News {
    /// The numbers of the messages that are new, or that are done with and were
    /// taken note of before. One that is both is not here: nobody knows of it.
    messages: BTreeSet<u64>,
    /// What is under way has changed.
    progress: bool,
    /// How soon it has to be on disk, once somebody has not asked yet.
    pressing: Option<Pressing>,
}

/// What is on its way to one client ([module documentation](self)).
#[derive(Debug, Default)]
pub struct Outgoing {
    /// The messages that have not been sent yet. They have no packet
    /// identifier.
    waiting: Backlog<Waiting>,
    /// The messages whose PUBLISH has been sent and is not acknowledged, in
    /// the order they were sent: that is the order in which they came, and they
    /// keep their numbers.
    sent: BTreeMap<u64, Sent>,
    /// The memory count of these.
    sent_bytes: usize,
    /// The packet identifiers whose PUBREL has been sent and is not
    /// acknowledged, in the order of the PUBREC packets.
    released: BTreeMap<u64, u16>,
    /// The packet identifiers in use: those of `sent` and of `released`.
    under_way: HashMap<u16, Step>,
    /// The packet identifier that was given out last.
    last_id: u16,
    /// The number that was given out last, for the order of `released`.
    last_number: u64,
    /// `None` while the client is away.
    quota: Option<Quota>,
    /// Whether messages that wait have been dropped to make room, and some have
    /// waited ever since.
    full: bool,
    /// How many messages have been dropped and not been asked for yet
    /// ([`Self::take_dropped`]).
    dropped: u64,
    /// `None` when nobody keeps it.
    news: Option<News>,
}

impl Outgoing {
    /// How many messages wait to be sent.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// How much memory the messages take that wait and those that have been
    /// sent and not acknowledged, in bytes: their topic names, payloads and
    /// properties, and what is needed to keep them.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.waiting.bytes() + self.sent_bytes
    }

    /// How many messages have been sent and not completely acknowledged.
    #[must_use]
    pub fn under_way(&self) -> usize {
        self.under_way.len()
    }

    /// Forget the messages on topics for which `may_hear` is not true: the
    /// session goes on with somebody else, for whom they are not. They do not
    /// count as dropped.
    ///
    /// Of a message whose PUBREL is outstanding only the packet identifier is
    /// left. The client has the message, and the exchange is completed.
    pub fn keep_for(&mut self, may_hear: impl Fn(&str) -> bool) {
        let gone = self
            .waiting
            .retain(|waiting| may_hear(&waiting.message.topic));
        self.are_gone(gone);
        let sent = self.sent.iter();
        let gone: Vec<u64> = sent
            .filter(|(_, sent)| !may_hear(&sent.message.topic))
            .map(|(&number, _)| number)
            .collect();
        for number in gone {
            self.give_up(number);
        }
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

    /// Put `message`, whose time is over at `expires`, behind the others. When
    /// it is sent is up to [`Self::next_message`].
    ///
    /// It is kept with everything it was published with, but for two
    /// properties. A Topic Alias belongs to the network connection of the
    /// publisher (5.0 §3.3.2.3.4), and a Subscription Identifier to the
    /// subscription of a receiver (§3.3.4 `[MQTT-3.3.4-6]`).
    pub fn push(&mut self, mut message: PublishV5, expires: Option<Instant>) {
        message.properties.retain(|property| {
            !matches!(
                property,
                Property::TopicAlias(_) | Property::SubscriptionIdentifier(_)
            )
        });
        let bytes = memory_waiting(&message);
        let number = self.waiting.push(Waiting { message, expires }, bytes);
        if let Some(news) = &mut self.news {
            news.messages.insert(number);
            // One for a client that is there is on its way in a moment.
            let pressing = match self.quota {
                Some(_) => Pressing::Later,
                None => Pressing::Soon,
            };
            news.pressing = news.pressing.max(Some(pressing));
        }
    }

    /// Delete the messages that wait and whose time is over at `now`. When none
    /// is left, there is room again.
    pub fn drop_expired(&mut self, now: Option<Instant>) {
        if let Some(now) = now {
            let gone = self.waiting.drop_expired(now);
            self.are_gone(gone);
        }
        self.full &= self.waiting.len() > 0;
    }

    /// [`Self::drop_expired`], and then drop others until what waits is within
    /// `limits`, in the order the [module documentation](self) gives. Returns
    /// whether the limit has been reached: messages were dropped to make room,
    /// for the first time since nothing waited.
    pub fn make_room(&mut self, limits: &SessionLimits, now: Option<Instant>) -> bool {
        self.drop_expired(now);
        let was_full = self.full;
        while self.waiting.len() > 1
            && (self.waiting.len() > limits.max_waiting_messages
                || self.waiting.bytes() > limits.max_waiting_bytes)
        {
            let dropped = self.waiting.drop_one().map(|(number, ..)| number);
            self.are_gone(dropped);
            self.dropped += 1;
            self.full = true;
        }
        self.full && !was_full
    }

    /// How many messages have been dropped since the last time somebody asked,
    /// because of the limits or because the client does not take them. Those
    /// whose time was over are not among them: that is what their publisher
    /// wanted.
    pub const fn take_dropped(&mut self) -> u64 {
        std::mem::replace(&mut self.dropped, 0)
    }

    /// The next PUBLISH to be sent at `now`, with its packet identifier and
    /// what is left of its time. `None` when every place is taken, when there is
    /// nothing to be sent, or while the client is away.
    ///
    /// Whoever asks sends what is returned: it is under way from here on.
    pub fn next_message(&mut self, now: Option<Instant>) -> Option<PublishV5> {
        let quota = self.quota.as_ref()?;
        if quota.sent + self.released.len() >= usize::from(quota.intake.places.get()) {
            return None;
        }
        self.discard_what_is_too_large();
        // What was sent on an earlier connection comes first.
        let quota = self.quota.as_mut()?;
        if let Some((&number, sent)) = self.sent.range(quota.next..).next() {
            if !quota.admits(sent.bytes) {
                return None;
            }
            quota.take(number, sent.bytes);
            let mut message = sent.message.clone();
            message.dup = true;
            set_time_left(&mut message.properties, sent.expires, now);
            return Some(message);
        }
        let bytes = memory_under_way(&self.waiting.front()?.message);
        if !quota.admits(bytes) {
            return None;
        }
        // There is one: fewer than all places are in use, 65 535 at most.
        let packet_id = self.next_id()?;
        let (
            number,
            Waiting {
                mut message,
                expires,
            },
        ) = self.waiting.pop()?;
        message.packet_id = Some(packet_id);
        set_time_left(&mut message.properties, expires, now);
        if let Some(quota) = &mut self.quota {
            quota.take(number, bytes);
        }
        self.under_way
            .insert(packet_id, Step::Acknowledgement(number));
        let sent = Sent {
            message: message.clone(),
            expires,
            bytes,
        };
        self.sent.insert(number, sent);
        self.sent_bytes += bytes;
        self.has_moved();
        Some(message)
    }

    /// Discard the messages the client does not take, as far as they are the
    /// next ones to be sent.
    fn discard_what_is_too_large(&mut self) {
        let Some(Quota { intake, next, .. }) = self.quota else {
            return;
        };
        while let Some((&number, sent)) = self.sent.range(next..).next() {
            if intake.takes(&sent.message) {
                return;
            }
            self.give_up(number);
            self.dropped += 1;
        }
        while let Some(Waiting { message, .. }) = self.waiting.front() {
            if intake.takes(message) {
                return;
            }
            let dropped = self.waiting.pop().map(|(number, _)| number);
            self.are_gone(dropped);
            self.dropped += 1;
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
            self.has_moved();
        }
    }

    /// Nothing more is sent of the message with this number, and its packet
    /// identifier is free, although the client has not acknowledged it.
    fn give_up(&mut self, number: u64) {
        let sent = self.sent.get(&number);
        if let Some(packet_id) = sent.and_then(|sent| sent.message.packet_id) {
            self.under_way.remove(&packet_id);
        }
        self.forget(number);
    }

    /// The PUBLISH with this number is not sent again.
    fn forget(&mut self, number: u64) {
        if let Some(sent) = self.sent.remove(&number) {
            self.sent_bytes -= sent.bytes;
            if let Some(quota) = &mut self.quota {
                quota.free(number, sent.bytes);
            }
            self.are_gone([number]);
            self.has_moved();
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

    // ---- The place on disk -----------------------------------------------

    /// Somebody keeps it from now on, or nobody does.
    pub(super) fn keep(&mut self, kept: bool) {
        if !kept {
            self.news = None;
        } else if self.news.is_none() {
            self.all_is_new();
        }
    }

    /// Nothing of it is on disk.
    pub(super) fn all_is_new(&mut self) {
        let sent = self.sent.keys().copied();
        self.news = Some(News {
            messages: sent.chain(self.waiting.numbers()).collect(),
            progress: true,
            pressing: None,
        });
    }

    /// The messages with these numbers are done with.
    fn are_gone(&mut self, numbers: impl IntoIterator<Item = u64>) {
        let Some(news) = &mut self.news else {
            return;
        };
        for number in numbers {
            // One nobody has taken note of yet is forgotten.
            if !news.messages.remove(&number) {
                news.messages.insert(number);
            }
            news.pressing = news.pressing.max(Some(Pressing::Later));
        }
    }

    /// What is under way has changed.
    fn has_moved(&mut self) {
        if let Some(news) = &mut self.news {
            news.progress = true;
            news.pressing = news.pressing.max(Some(Pressing::Later));
        }
    }

    /// How soon that has to be on disk which has changed since this was last
    /// asked; `None` when nothing has.
    pub(super) fn take_pressing(&mut self) -> Option<Pressing> {
        self.news.as_mut()?.pressing.take()
    }

    /// Take note of one message that is new or done with, by its number, with
    /// `clock` for its expiry.
    pub(super) fn take_message(&mut self, clock: &Clock) -> Option<(u64, Option<KeptMessage>)> {
        let number = self.news.as_mut()?.messages.pop_first()?;
        let sent = self.sent.get(&number);
        let sent = sent.map(|sent| (&sent.message, sent.expires));
        let waiting = self.waiting.get(number);
        let waiting = waiting.map(|waiting| (&waiting.message, waiting.expires));
        let message = sent.or(waiting).map(|(message, expires)| KeptMessage {
            message: PublishV5 {
                packet_id: None,
                ..message.clone()
            },
            expires: expires.map(|expires| clock.date(expires)),
        });
        Some((number, message))
    }

    /// Whether what is under way has changed since it was last taken note of.
    pub(super) fn take_moved(&mut self) -> bool {
        let news = self.news.as_mut();
        news.is_some_and(|news| std::mem::take(&mut news.progress))
    }

    /// What is under way.
    pub(super) fn progress(&self) -> KeptProgress {
        let sent = self.sent.iter();
        KeptProgress {
            last_id: self.last_id,
            under_way: sent
                .filter_map(|(&number, sent)| Some((number, sent.message.packet_id?)))
                .collect(),
            released: self.released().collect(),
            ..KeptProgress::default()
        }
    }

    /// What was on its way when it was taken note of last. `messages` that are
    /// under way in `progress` have been sent, and the others wait unless their
    /// time is over.
    ///
    /// The next packet identifier is [`FURTHER`] on. The client may have been sent
    /// others after the last one that is known here, and take a new message for
    /// one of those.
    pub(super) fn restored(
        progress: &KeptProgress,
        mut messages: BTreeMap<u64, KeptMessage>,
        clock: &Clock,
    ) -> Self {
        let mut outgoing = Self {
            last_id: progress.last_id.wrapping_add(FURTHER),
            ..Self::default()
        };
        let next = messages.keys().next_back().map_or(0, |last| last + 1);
        for &(number, packet_id) in &progress.under_way {
            let is_free = packet_id != 0 && !outgoing.under_way.contains_key(&packet_id);
            let Some(kept) = messages.remove(&number).filter(|_| is_free) else {
                continue;
            };
            let message = PublishV5 {
                packet_id: Some(packet_id),
                ..kept.message
            };
            let step = Step::Acknowledgement(number);
            outgoing.under_way.insert(packet_id, step);
            let bytes = memory_under_way(&message);
            outgoing.sent_bytes += bytes;
            let expires = kept.expires.map(|date| clock.moment(date));
            let sent = Sent {
                message,
                expires,
                bytes,
            };
            outgoing.sent.insert(number, sent);
        }
        for &packet_id in &progress.released {
            if packet_id != 0 && !outgoing.under_way.contains_key(&packet_id) {
                let number = outgoing.next_number();
                outgoing.released.insert(number, packet_id);
                outgoing
                    .under_way
                    .insert(packet_id, Step::Completion(number));
            }
        }
        let mut news = News::default();
        for (number, kept) in messages {
            if kept.expires.is_some_and(|date| date <= clock.calendar) {
                news.messages.insert(number);
                news.pressing = Some(Pressing::Later);
                continue;
            }
            let expires = kept.expires.map(|date| clock.moment(date));
            let message = kept.message;
            let bytes = memory_waiting(&message);
            outgoing.waiting.go_on_at(number);
            outgoing.waiting.push(Waiting { message, expires }, bytes);
        }
        outgoing.waiting.go_on_at(next);
        outgoing.news = Some(news);
        outgoing
    }
}

#[cfg(test)]
mod tests {
    //! The packet identifiers, and what a message counts as. What is sent when
    //! is in `tests/sessions`.

    use super::{Intake, Outgoing, PLACE, PLACE_WAITING, memory_under_way, memory_waiting};
    use crate::limits::SessionLimits;
    use crate::packet::QoS;
    use crate::v5::packet::PublishV5;
    use crate::v5::property::Property;
    use bytes::Bytes;
    use std::num::NonZeroU16;

    /// A message at `QoS` 1.
    fn message(topic: &str, payload: &str) -> PublishV5 {
        PublishV5 {
            topic: topic.to_owned(),
            qos: QoS::AtLeastOnce,
            retain: false,
            dup: false,
            packet_id: None,
            properties: vec![],
            payload: Bytes::copy_from_slice(payload.as_bytes()),
        }
    }

    /// Everything a packet identifier can be is under way.
    fn full() -> Outgoing {
        let mut outgoing = Outgoing::default();
        outgoing.connect(Intake {
            places: NonZeroU16::MAX,
            bytes: usize::MAX,
            max_packet_size: None,
        });
        for _ in 0..70_000 {
            outgoing.push(message("t", ""), None);
        }
        let given: Vec<Option<u16>> = std::iter::from_fn(|| outgoing.next_message(None))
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
        assert_eq!(outgoing.next_message(None), None);
    }

    #[test]
    fn the_only_free_packet_identifier_is_found_wherever_it_is() {
        for free in [1, 2, 40_000, u16::MAX - 1, u16::MAX] {
            let mut outgoing = full();
            outgoing.acknowledged(free);
            assert_eq!(outgoing.next_id(), Some(free));
            let next = outgoing.next_message(None);
            assert_eq!(next.and_then(|message| message.packet_id), Some(free));
            assert_eq!(outgoing.next_id(), None);
        }
    }

    /// Its place, its packet identifier and its memory are free, whether it
    /// waits or has been sent.
    #[test]
    fn nothing_is_left_of_a_message_that_is_not_for_the_new_user() {
        let mut outgoing = Outgoing::default();
        outgoing.connect(Intake {
            places: NonZeroU16::MIN.saturating_add(3),
            bytes: usize::MAX,
            max_packet_size: None,
        });
        for topic in ["a", "b", "a", "b", "a", "b"] {
            outgoing.push(message(topic, "1"), None);
        }
        let sent = std::iter::from_fn(|| outgoing.next_message(None)).count();
        assert_eq!((sent, outgoing.waiting()), (4, 2));
        outgoing.keep_for(|topic| topic == "b");
        assert_eq!((outgoing.under_way(), outgoing.waiting()), (2, 1));
        let one = message("b", "1");
        assert_eq!(
            outgoing.bytes(),
            2 * memory_under_way(&one) + memory_waiting(&one)
        );
        // There are two places now, and one message waits.
        let next = outgoing.next_message(None);
        assert_eq!(next.and_then(|message| message.packet_id), Some(5));
        assert_eq!(outgoing.next_message(None), None);
        outgoing.keep_for(|_| false);
        assert_eq!((outgoing.under_way(), outgoing.bytes()), (0, 0));
    }

    #[test]
    fn a_message_counts_its_place_and_its_buffers_and_its_topic_twice_while_it_waits() {
        // 32 bytes on top for each allocation. A payload has a buffer and a
        // reference count.
        let empty = message("", "");
        assert_eq!(memory_waiting(&empty), PLACE_WAITING);
        assert_eq!(memory_under_way(&empty), PLACE);
        let state = PublishV5 {
            properties: vec![Property::ContentType("text/plain".to_owned())],
            ..message("state/lamp", "21.5")
        };
        let property = size_of::<Property>() + 32 + 42;
        assert_eq!(
            memory_waiting(&state),
            PLACE_WAITING + 2 * 42 + (4 + 64) + property
        );
        assert_eq!(memory_under_way(&state), PLACE + 42 + (4 + 64) + property);
        // The numbers the documentation gives.
        if cfg!(target_pointer_width = "64") {
            assert_eq!((PLACE_WAITING, PLACE), (552, 432));
        }
    }

    #[test]
    fn as_many_messages_wait_as_the_memory_allows() {
        let one = memory_waiting(&message("a", "1"));
        for (max_waiting_bytes, left) in [
            (3 * one, vec!["a", "b", "c"]),
            // One byte less, and the oldest goes.
            (3 * one - 1, vec!["b", "c"]),
            (2 * one, vec!["b", "c"]),
            (2 * one - 1, vec!["c"]),
            // The newest always stays.
            (one - 1, vec!["c"]),
            (0, vec!["c"]),
        ] {
            let limits = SessionLimits {
                max_waiting_bytes,
                ..SessionLimits::DEFAULT
            };
            let mut outgoing = Outgoing::default();
            for topic in ["a", "b", "c"] {
                outgoing.push(message(topic, "1"), None);
                outgoing.make_room(&limits, None);
            }
            assert_eq!(outgoing.bytes(), left.len() * one);
            outgoing.connect(Intake {
                places: NonZeroU16::MAX,
                bytes: usize::MAX,
                max_packet_size: None,
            });
            let sent: Vec<String> = std::iter::from_fn(|| outgoing.next_message(None))
                .map(|message| message.topic)
                .collect();
            assert_eq!(sent, left);
            // What has been sent counts until it is acknowledged, and then
            // nothing is left of the count.
            let one = memory_under_way(&message("a", "1"));
            assert_eq!(outgoing.bytes(), left.len() * one);
            for packet_id in 1..=u16::MAX {
                outgoing.acknowledged(packet_id);
            }
            assert_eq!(outgoing.bytes(), 0);
        }
    }
}

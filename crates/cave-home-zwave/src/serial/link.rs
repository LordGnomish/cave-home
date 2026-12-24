// SPDX-License-Identifier: Apache-2.0
//! The home's side of the line: a message at a time, acknowledged or sent again.
//!
//! From the "Serial API Host Application Programming Guide" of Silicon Labs,
//! version 8.1.0, chapter "Transmission". Nothing here touches a line or a
//! clock: octets and the time go in, octets and events come out.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::frame::{Frame, Message, Reader};

/// "Data Frame Reception Timeout".
const RECEIVING: Duration = Duration::from_millis(1500);
/// "Data Frame Delivery Timeout".
const DELIVERY: Duration = Duration::from_millis(1600);
/// "MUST NOT carry out more than three retransmissions".
const REPEATS: u32 = 3;
/// The waiting period: this, and `PAUSE_MORE` for every time it was sent again.
const PAUSE: Duration = Duration::from_millis(100);
const PAUSE_MORE: Duration = Duration::from_secs(1);

/// After this order a stick may damage its acknowledgement: from version 7.19 on
/// the upper four bits can be anything, as node-zwave-js 15.34.1 (MIT) has it.
const SOFT_RESET: u8 = 0x08;

/// What a [`Link`] has to say.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkEvent {
    /// The stick has the last message.
    Delivered,
    /// It does not take it, however often that was sent.
    NotDelivered,
    /// It says something.
    Heard(Message),
}

#[derive(Debug)]
enum State {
    Idle,
    /// Sent, and not acknowledged.
    Sent {
        since: Instant,
    },
    /// Not taken; it is sent again at this time.
    Pausing {
        until: Instant,
    },
}

/// One connection with a stick.
#[derive(Debug)]
pub struct Link {
    state: State,
    /// The message on its way, and how often it was sent again.
    frame: Vec<u8>,
    repeats: u32,
    /// Whether its acknowledgement may be damaged.
    odd_ack: bool,
    reader: Reader,
    /// Since when a message is arriving.
    receiving: Option<Instant>,
    output: Vec<u8>,
    events: VecDeque<LinkEvent>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            state: State::Idle,
            frame: Vec::new(),
            repeats: 0,
            odd_ack: false,
            reader: Reader::default(),
            receiving: None,
            // "Send the NAK": whatever the stick was saying is over.
            output: vec![0x15],
            events: VecDeque::new(),
        }
    }
}

impl Link {
    /// Whether a message can be sent.
    #[must_use]
    pub const fn is_free(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// Send a message. One that does not fit into a frame, or comes while
    /// another is on its way, is not delivered.
    pub fn send(&mut self, message: &Message, now: Instant) {
        let frame = message.frame().filter(|_| self.is_free());
        let Some(frame) = frame else {
            self.events.push_back(LinkEvent::NotDelivered);
            return;
        };
        self.frame = frame;
        self.repeats = 0;
        self.odd_ack = message.function == SOFT_RESET;
        self.send_frame(now);
    }

    fn send_frame(&mut self, now: Instant) {
        self.output.extend(&self.frame);
        self.state = State::Sent { since: now };
    }

    /// Octets have arrived.
    pub fn receive(&mut self, octets: &[u8], now: Instant) {
        self.tick(now);
        for octet in octets {
            let is_odd = self.odd_ack && matches!(self.state, State::Sent { .. });
            if is_odd && !self.reader.is_waiting() && octet & 0x0F == 0x06 {
                self.acknowledged();
                continue;
            }
            self.reader.add(&[*octet]);
            while let Some(frame) = self.reader.next_frame() {
                self.take(frame, now);
            }
        }
        self.receiving = match self.receiving {
            _ if !self.reader.is_waiting() => None,
            None => Some(now),
            since => since,
        };
    }

    fn take(&mut self, frame: Frame, now: Instant) {
        // The next one begins now.
        self.receiving = None;
        let is_sent = matches!(self.state, State::Sent { .. });
        match frame {
            Frame::Message(message) => {
                self.output.push(0x06);
                self.events.push_back(LinkEvent::Heard(message));
            }
            Frame::Damaged => self.output.push(0x15),
            Frame::Ack if is_sent => self.acknowledged(),
            Frame::Nak | Frame::Can if is_sent => self.not_taken(now, Duration::ZERO),
            // To nothing that is on its way.
            Frame::Ack | Frame::Nak | Frame::Can => {}
        }
    }

    fn acknowledged(&mut self) {
        self.state = State::Idle;
        self.events.push_back(LinkEvent::Delivered);
    }

    /// The stick has not taken the message, and `waited` has passed since.
    fn not_taken(&mut self, now: Instant, waited: Duration) {
        if self.repeats == REPEATS {
            self.state = State::Idle;
            self.events.push_back(LinkEvent::NotDelivered);
            return;
        }
        let pause = PAUSE + PAUSE_MORE * self.repeats;
        self.repeats += 1;
        self.state = State::Pausing {
            until: now + pause.saturating_sub(waited),
        };
    }

    /// Time has passed.
    pub fn tick(&mut self, now: Instant) {
        if self.receiving.is_some_and(|since| now >= since + RECEIVING) {
            // "MUST NOT issue a NAK frame after aborting the reception".
            self.reader.give_up();
            self.receiving = None;
        }
        if let State::Sent { since } = self.state {
            let waited = now.saturating_duration_since(since);
            if waited >= DELIVERY {
                // "MAY compensate for the 1600 ms already elapsed".
                self.not_taken(now, waited);
            }
        }
        if matches!(self.state, State::Pausing { until } if now >= until) {
            self.send_frame(now);
        }
    }

    /// When [`Self::tick`] has something to do.
    #[must_use]
    pub fn next_tick(&self) -> Option<Instant> {
        let sending = match self.state {
            State::Idle => None,
            State::Sent { since } => Some(since + DELIVERY),
            State::Pausing { until } => Some(until),
        };
        let receiving = self.receiving.map(|since| since + RECEIVING);
        sending.into_iter().chain(receiving).min()
    }

    /// What has to go to the stick.
    pub fn output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    /// What has happened.
    pub fn event(&mut self) -> Option<LinkEvent> {
        self.events.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION: [u8; 5] = [0x01, 0x03, 0x00, 0x15, 0xE9];

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    fn events(link: &mut Link) -> Vec<LinkEvent> {
        std::iter::from_fn(|| link.event()).collect()
    }

    /// A link that has just sent a message.
    fn sent(function: u8) -> (Link, Instant) {
        let (mut link, now) = (Link::default(), Instant::now());
        assert_eq!(link.output(), [0x15]);
        assert!(link.is_free());
        link.send(&Message::order(function, Vec::new()), now);
        assert!(!link.is_free());
        (link, now)
    }

    #[test]
    fn a_message_is_there_when_it_is_acknowledged() {
        let (mut link, now) = sent(0x15);
        assert_eq!(link.output(), VERSION);
        assert_eq!(events(&mut link), []);
        link.receive(&[0x06], now);
        assert_eq!(events(&mut link), [LinkEvent::Delivered]);
        assert!(link.is_free());
        assert_eq!(link.next_tick(), None);
        // A second one means nothing.
        link.receive(&[0x06, 0x15, 0x18], now);
        assert_eq!(events(&mut link), []);
        assert_eq!(link.output(), []);
    }

    #[test]
    fn a_message_nobody_takes_is_sent_four_times() {
        let (mut link, begin) = sent(0x15);
        assert_eq!(link.output(), VERSION);
        // 1600 ms of silence count for the pauses of 100, 1100 and 2100 ms.
        let mut at = begin;
        for wait in [1600, 1600, 2100] {
            assert_eq!(link.next_tick(), Some(at + ms(1600)));
            link.tick(at + ms(1599));
            assert_eq!(link.next_tick(), Some(at + ms(1600)));
            link.tick(at + ms(wait - 1));
            assert_eq!(link.output(), [], "{wait}");
            at += ms(wait);
            link.tick(at);
            assert_eq!(link.output(), VERSION, "{wait}");
            assert_eq!(events(&mut link), []);
        }
        link.tick(at + ms(1600));
        assert_eq!(events(&mut link), [LinkEvent::NotDelivered]);
        assert_eq!(link.output(), []);
        assert!(link.is_free());
    }

    #[test]
    fn a_message_that_is_refused_waits_longer_every_time() {
        for refusal in [0x15, 0x18] {
            let (mut link, mut at) = sent(0x15);
            assert_eq!(link.output(), VERSION);
            for pause in [100, 1100, 2100] {
                link.receive(&[refusal], at);
                assert_eq!(link.next_tick(), Some(at + ms(pause)));
                link.tick(at + ms(pause - 1));
                assert_eq!(link.output(), []);
                at += ms(pause);
                link.tick(at);
                assert_eq!(link.output(), VERSION);
            }
            link.receive(&[refusal], at);
            assert_eq!(events(&mut link), [LinkEvent::NotDelivered]);
        }
    }

    #[test]
    fn what_the_stick_says_is_acknowledged() {
        let (mut link, now) = sent(0x15);
        link.output();
        link.receive(&VERSION, now);
        let heard = LinkEvent::Heard(Message::order(0x15, Vec::new()));
        assert_eq!(events(&mut link), [heard]);
        assert_eq!(link.output(), [0x06]);
        assert!(!link.is_free(), "that was no acknowledgement");
        link.receive(&[0x01, 0x03, 0x00, 0x15, 0x00], now);
        assert_eq!(events(&mut link), []);
        assert_eq!(link.output(), [0x15]);
    }

    #[test]
    fn half_a_message_is_given_up_without_a_word() {
        let (mut link, now) = (Link::default(), Instant::now());
        link.output();
        link.receive(&VERSION[..2], now);
        link.receive(&VERSION[2..3], now + ms(1000));
        assert_eq!(link.next_tick(), Some(now + ms(1500)));
        link.tick(now + ms(1499));
        assert!(link.next_tick().is_some());
        // What comes now is the next message.
        link.receive(&VERSION, now + ms(1500));
        assert_eq!(events(&mut link).len(), 1);
        assert_eq!(link.output(), [0x06]);
        assert_eq!(link.next_tick(), None);
    }

    /// The time runs for each message, and not from the first one on.
    #[test]
    fn a_message_behind_another_has_its_own_time() {
        let (mut link, now) = (Link::default(), Instant::now());
        link.receive(&VERSION[..4], now);
        link.receive(&[0xE9, 0x01], now + ms(1400));
        assert_eq!(link.next_tick(), Some(now + ms(2900)));
        link.receive(&VERSION[1..], now + ms(2800));
        assert_eq!(events(&mut link).len(), 2);
    }

    #[test]
    fn only_a_restart_may_be_acknowledged_with_something_odd() {
        let (mut link, now) = sent(SOFT_RESET);
        link.receive(&[0xA6], now);
        assert_eq!(events(&mut link), [LinkEvent::Delivered]);
        let (mut link, now) = sent(0x15);
        link.receive(&[0xA6], now);
        assert_eq!(events(&mut link), []);
        // An octet within a message is none.
        let (mut link, now) = sent(SOFT_RESET);
        let news = Message::order(0x26, vec![0x26]).frame().unwrap_or_default();
        link.receive(&news, now);
        let heard = LinkEvent::Heard(Message::order(0x26, vec![0x26]));
        assert_eq!(events(&mut link), [heard]);
    }

    #[test]
    fn a_message_at_the_wrong_time_is_not_delivered() {
        let (mut link, now) = sent(0x15);
        link.output();
        link.send(&Message::order(0x20, Vec::new()), now);
        assert_eq!(events(&mut link), [LinkEvent::NotDelivered]);
        assert_eq!(link.output(), []);
        link.receive(&[0x06], now);
        assert_eq!(events(&mut link), [LinkEvent::Delivered]);
        link.send(&Message::order(0x20, vec![0; 253]), now);
        assert_eq!(events(&mut link), [LinkEvent::NotDelivered]);
        assert!(link.is_free());
    }
}

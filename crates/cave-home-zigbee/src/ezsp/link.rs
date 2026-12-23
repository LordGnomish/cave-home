// SPDX-License-Identifier: Apache-2.0
//! The host's side of an ASH connection: numbers, acknowledgements, repeats.
//!
//! From "UART-EZSP Gateway Protocol Reference" (UG101), Silicon Labs, version
//! 9.0.0, chapters "CONNECTED State", "FAILED State" and "Configuration
//! Parameters". Nothing here touches a line or a clock: bytes and the time go
//! in, bytes and events come out.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::ash::{AshFramer, Frame};

/// The version of ASH that the reference describes ("RSTACK Frame Format").
const ASH_VERSION: u8 = 2;

/// `T_RSTACK_MAX`. The reference names it and gives no value; a stick takes
/// about a second to start.
const RESET_ANSWER: Duration = Duration::from_secs(3);
/// "the Host should retry the reset process up to five times".
const RESET_REPEATS: u32 = 5;

/// `T_RX_ACK_INIT`, `T_RX_ACK_MIN` and `T_RX_ACK_MAX`.
const ANSWER_FIRST: Duration = Duration::from_millis(1600);
const ANSWER_LEAST: Duration = Duration::from_millis(400);
const ANSWER_MOST: Duration = Duration::from_millis(3200);
/// `ACK_TIMEOUTS`.
const MISSES: u32 = 4;
/// `TX_K`.
const WINDOW: usize = 5;
/// `T_LOCAL_NOTRDY`, which has to be shorter than the second after which the
/// stick goes on (`T_REMOTE_NOTRDY`).
const STILL_BUSY: Duration = Duration::from_millis(500);

/// What a [`Link`] has to say.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkEvent {
    /// The stick has started, for the reason `code`.
    Up { code: u8 },
    /// An EZSP frame has arrived.
    Data(Vec<u8>),
    /// It is over. [`Link::start`] begins anew.
    Down(Down),
}

/// Why a connection has ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Down {
    /// The stick has never answered.
    Silent,
    /// It speaks another version of ASH.
    OtherVersion(u8),
    /// It has not acknowledged a frame, however often that was sent.
    NoAnswer,
    /// It has started afresh by itself, for this reason.
    Restarted(u8),
    /// It has failed, for this reason.
    Failed(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Closed,
    /// Waiting for the answer to the reset number `sent`.
    Resetting {
        sent: u32,
        since: Instant,
    },
    Connected,
}

#[derive(Debug)]
struct Sent {
    number: u8,
    data: Vec<u8>,
    at: Instant,
    again: bool,
}

/// One connection with a stick.
#[derive(Debug)]
pub struct Link {
    state: State,
    framer: AshFramer,
    output: Vec<u8>,
    events: VecDeque<LinkEvent>,
    /// The number of the next frame that is new.
    next: u8,
    /// Sent and not acknowledged, the oldest first.
    sent: VecDeque<Sent>,
    /// Not sent yet: the window is full.
    waiting: VecDeque<Vec<u8>>,
    /// The number of the next frame that is to arrive.
    expected: u8,
    /// The Reject Condition: a gap has been told and is not closed.
    rejecting: bool,
    /// `t_rx_ack`.
    patience: Duration,
    misses: u32,
    /// When the oldest frame was sent last, or something was acknowledged.
    waiting_since: Instant,
    /// When the stick was told last that the host is busy, if it is.
    busy_since: Option<Instant>,
}

impl Default for Link {
    fn default() -> Self {
        Self::new()
    }
}

impl Link {
    /// A connection that has not begun.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: State::Closed,
            framer: AshFramer::new(),
            output: Vec::new(),
            events: VecDeque::new(),
            next: 0,
            sent: VecDeque::new(),
            waiting: VecDeque::new(),
            expected: 0,
            rejecting: false,
            patience: ANSWER_FIRST,
            misses: 0,
            waiting_since: Instant::now(),
            busy_since: None,
        }
    }

    /// Ask the stick to start afresh.
    pub fn start(&mut self, now: Instant) {
        *self = Self::new();
        self.write(&Frame::Reset);
        self.state = State::Resetting {
            sent: 1,
            since: now,
        };
    }

    /// Send an EZSP frame, as soon as there is room for it.
    pub fn send(&mut self, data: Vec<u8>, now: Instant) {
        self.waiting.push_back(data);
        self.fill_window(now);
    }

    /// Say whether the host has room for more callbacks.
    pub fn set_ready(&mut self, ready: bool, now: Instant) {
        if self.state != State::Connected || ready == self.busy_since.is_none() {
            return;
        }
        self.busy_since = (!ready).then_some(now);
        self.acknowledge();
    }

    /// Take what has arrived on the line.
    pub fn receive(&mut self, bytes: &[u8], now: Instant) {
        self.framer.push(bytes);
        while let Some(frame) = self.framer.next_frame() {
            match frame.and_then(|frame| Frame::from_ash(&frame)) {
                Ok(frame) => self.hear(frame, now),
                Err(_) if self.state == State::Connected => self.reject(),
                // Before the stick has started, noise is to be expected.
                Err(_) => {}
            }
        }
    }

    /// The bytes that are to go out on the line.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    pub fn next_event(&mut self) -> Option<LinkEvent> {
        self.events.pop_front()
    }

    /// When [`tick`](Self::tick) has something to do.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        match self.state {
            State::Closed => None,
            State::Resetting { since, .. } => Some(since + RESET_ANSWER),
            State::Connected => {
                let answer = (!self.sent.is_empty()).then(|| self.waiting_since + self.patience);
                let busy = self.busy_since.map(|since| since + STILL_BUSY);
                answer.into_iter().chain(busy).min()
            }
        }
    }

    /// Do what is due at `now`.
    pub fn tick(&mut self, now: Instant) {
        match self.state {
            State::Closed => {}
            State::Resetting { sent, since } => {
                if now < since + RESET_ANSWER {
                } else if sent > RESET_REPEATS {
                    self.end(Down::Silent);
                } else {
                    self.write(&Frame::Reset);
                    self.state = State::Resetting {
                        sent: sent + 1,
                        since: now,
                    };
                }
            }
            State::Connected => {
                if self
                    .busy_since
                    .is_some_and(|since| now >= since + STILL_BUSY)
                {
                    self.busy_since = Some(now);
                    self.acknowledge();
                }
                if !self.sent.is_empty() && now >= self.waiting_since + self.patience {
                    if self.misses == MISSES {
                        self.end(Down::NoAnswer);
                        return;
                    }
                    self.misses += 1;
                    self.patience = (self.patience * 2).min(ANSWER_MOST);
                    self.send_again(now);
                }
            }
        }
    }

    fn hear(&mut self, frame: Frame, now: Instant) {
        match (self.state, frame) {
            (State::Resetting { .. }, Frame::ResetAck { version, code }) => {
                if version == ASH_VERSION {
                    self.state = State::Connected;
                    self.events.push_back(LinkEvent::Up { code });
                } else {
                    self.end(Down::OtherVersion(version));
                }
            }
            (State::Connected, Frame::ResetAck { code, .. }) => self.end(Down::Restarted(code)),
            (State::Connected, Frame::Error { code, .. }) => self.end(Down::Failed(code)),
            (State::Connected, Frame::Ack { ack, .. }) => {
                self.acknowledged(ack, now);
            }
            (State::Connected, Frame::Nak { ack, .. }) => {
                if self.acknowledged(ack, now) {
                    self.send_again(now);
                }
            }
            (
                State::Connected,
                Frame::Data {
                    number,
                    ack,
                    again,
                    data,
                },
            ) => {
                // With an impossible acknowledgement the frame is not valid.
                if !self.acknowledged(ack, now) {
                    return;
                }
                if number == self.expected {
                    self.expected = (self.expected + 1) & 7;
                    self.rejecting = false;
                    self.events.push_back(LinkEvent::Data(data));
                    self.acknowledge();
                } else if again {
                    // It is here already, and the stick does not know.
                    self.acknowledge();
                } else {
                    self.reject();
                }
            }
            // Only a host sends a reset, and before the stick has started
            // nothing else counts.
            _ => {}
        }
    }

    /// Everything before `ack` has arrived. Returns whether that can be.
    fn acknowledged(&mut self, ack: u8, now: Instant) -> bool {
        let first = self.sent.front().map_or(self.next, |sent| sent.number);
        let arrived = usize::from(ack.wrapping_sub(first) & 7);
        if arrived > self.sent.len() {
            self.reject();
            return false;
        }
        if arrived > 0 {
            for sent in self.sent.drain(..arrived) {
                // What was sent twice does not say how long one of them took.
                if !sent.again {
                    let took = now.saturating_duration_since(sent.at);
                    self.patience =
                        (self.patience * 7 / 8 + took / 2).clamp(ANSWER_LEAST, ANSWER_MOST);
                }
            }
            self.misses = 0;
            self.waiting_since = now;
            self.fill_window(now);
        }
        true
    }

    fn fill_window(&mut self, now: Instant) {
        while self.state == State::Connected && self.sent.len() < WINDOW {
            let Some(data) = self.waiting.pop_front() else {
                return;
            };
            if self.sent.is_empty() {
                self.waiting_since = now;
            }
            let number = self.next;
            self.next = (number + 1) & 7;
            self.write(&Frame::Data {
                number,
                ack: self.expected,
                again: false,
                data: data.clone(),
            });
            self.sent.push_back(Sent {
                number,
                data,
                at: now,
                again: false,
            });
        }
    }

    fn send_again(&mut self, now: Instant) {
        self.waiting_since = now;
        let mut frames = Vec::with_capacity(self.sent.len());
        for sent in &mut self.sent {
            sent.again = true;
            frames.push(Frame::Data {
                number: sent.number,
                ack: self.expected,
                again: true,
                data: sent.data.clone(),
            });
        }
        for frame in &frames {
            self.write(frame);
        }
    }

    fn acknowledge(&mut self) {
        let ready = self.busy_since.is_none();
        self.write(&Frame::Ack {
            ack: self.expected,
            ready,
        });
    }

    fn reject(&mut self) {
        if !std::mem::replace(&mut self.rejecting, true) {
            let ready = self.busy_since.is_none();
            self.write(&Frame::Nak {
                ack: self.expected,
                ready,
            });
        }
    }

    fn write(&mut self, frame: &Frame) {
        self.output.extend_from_slice(&frame.to_bytes());
    }

    fn end(&mut self, why: Down) {
        self.state = State::Closed;
        self.sent.clear();
        self.waiting.clear();
        self.events.push_back(LinkEvent::Down(why));
    }
}

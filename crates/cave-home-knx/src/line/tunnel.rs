// SPDX-License-Identifier: Apache-2.0
//! The rules of a tunnel (KNX specification 3/8/2 and 3/8/4), without a socket
//! and without a clock: frames and the time go in, frames and news come out.
//!
//! Over UDP every telegram has a number and is acknowledged. One that is not
//! is sent once more, and then the tunnel ends. Over TCP nothing gets lost, so
//! there is nothing to acknowledge.

use super::{NotSent, Times, Trouble};
use crate::cemi::{Cemi, Heard, Message};
use crate::knxip::{Endpoint, Frame, Status, Transport};
use crate::{GroupTelegram, IndividualAddress};
use std::collections::VecDeque;
use std::net::SocketAddrV4;
use tokio::time::Instant;

/// How often the hub asks whether the tunnel is still there before it takes it
/// for gone.
const HEARTBEATS: u8 = 4;

/// A frame that is to go out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    pub frame: Frame,
    /// Where to, if it is another place than the one the tunnel was asked of.
    pub to: Option<SocketAddrV4>,
}

/// What has happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// Telegrams can go, from this address.
    Open(IndividualAddress),
    /// The interface has said this (see [`crate::cemi`]).
    Heard(Vec<u8>),
    /// This telegram was on the bus.
    Sent(u64),
    NotSent(u64, NotSent),
    /// This one was on the bus after all: nobody has said so in time.
    Late(u64),
    /// A router was too slow and has lost so many telegrams.
    RouterLost(u16),
    /// Somebody speaks and wants a key for it.
    Secured,
    /// There is no connection, or none any more.
    Closed(Trouble),
    /// The hub wanted the end, and here it is.
    Over,
}

/// One tunnel, from the question for it to its end.
#[derive(Debug)]
pub struct Tunnel {
    times: Times,
    own: Endpoint,
    /// Where telegrams go, if it is another place.
    pub data: Option<SocketAddrV4>,
    state: State,
    /// The number of the next frame of the hub, and of the interface.
    next_out: u8,
    next_in: u8,
    waiting: VecDeque<(u64, GroupTelegram)>,
    under_way: Option<UnderWay>,
    /// The last one that nobody has confirmed in time.
    unconfirmed: Option<(u64, GroupTelegram)>,
    /// When the frame that is missing has to be there.
    missing: Option<Instant>,
    pub out: VecDeque<Out>,
    pub news: VecDeque<News>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The hub has asked for it.
    Asked {
        until: Instant,
    },
    Open {
        channel: u8,
        heartbeat: Heartbeat,
    },
    /// The hub has said goodbye, or will as soon as there is a tunnel.
    Leaving {
        until: Instant,
    },
    Closed,
}

/// The question whether the tunnel is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heartbeat {
    Next(Instant),
    Asked { until: Instant, times: u8 },
}

/// The one telegram that is on its way to the bus.
#[derive(Debug)]
struct UnderWay {
    ticket: u64,
    telegram: GroupTelegram,
    cemi: Vec<u8>,
    /// Whether the interface has it, and how often it was sent until then.
    has_arrived: bool,
    is_repeated: bool,
    /// What the interface said about it before it said that it has it.
    confirmed: Option<Result<(), NotSent>>,
    until: Instant,
}

impl Tunnel {
    /// Ask for a tunnel. `own` is where the hub wants to be answered.
    pub fn new(own: Endpoint, times: Times, now: Instant) -> Self {
        let mut tunnel = Self {
            times,
            own,
            data: None,
            state: State::Asked {
                until: now + times.answer,
            },
            next_out: 0,
            next_in: 0,
            waiting: VecDeque::new(),
            under_way: None,
            unconfirmed: None,
            missing: None,
            out: VecDeque::new(),
            news: VecDeque::new(),
        };
        tunnel.say(Frame::ConnectRequest {
            control: own,
            data: own,
        });
        tunnel
    }

    fn say(&mut self, frame: Frame) {
        self.out.push_back(Out { frame, to: None });
    }

    fn say_data(&mut self, frame: Frame) {
        let to = self.data;
        self.out.push_back(Out { frame, to });
    }

    /// Have `telegram` on the bus after those that wait already.
    pub fn send(&mut self, ticket: u64, telegram: GroupTelegram, now: Instant) {
        if matches!(self.state, State::Open { .. }) {
            self.waiting.push_back((ticket, telegram));
            self.next(now);
        } else {
            let news = News::NotSent(ticket, NotSent::NoConnection);
            self.news.push_back(news);
        }
    }

    /// Send what waits, if nothing is under way.
    fn next(&mut self, now: Instant) {
        while self.under_way.is_none() {
            let State::Open { channel, .. } = self.state else {
                return;
            };
            let Some((ticket, telegram)) = self.waiting.pop_front() else {
                return;
            };
            let Ok(cemi) = Cemi::new(Message::Request, telegram.clone()).encode() else {
                let news = News::NotSent(ticket, NotSent::TooLong);
                self.news.push_back(news);
                continue;
            };
            let is_tcp = self.own.transport == Transport::Tcp;
            let patience = if is_tcp {
                self.times.confirmation
            } else {
                self.times.ack
            };
            self.say_data(Frame::TunnellingRequest {
                channel,
                sequence: self.next_out,
                cemi: cemi.clone(),
            });
            self.under_way = Some(UnderWay {
                ticket,
                telegram,
                cemi,
                has_arrived: is_tcp,
                is_repeated: false,
                confirmed: None,
                until: now + patience,
            });
            if is_tcp {
                self.next_out = self.next_out.wrapping_add(1);
            }
        }
    }

    /// The interface has said `frame`.
    pub fn hear(&mut self, frame: Frame, now: Instant) {
        match self.state {
            State::Asked { .. } => self.hear_answer(&frame, now),
            State::Open { channel, .. } => self.hear_open(channel, frame, now),
            State::Leaving { .. } => self.hear_leaving(&frame),
            State::Closed => {}
        }
    }

    fn hear_answer(&mut self, frame: &Frame, now: Instant) {
        match frame {
            Frame::ConnectResponse {
                channel,
                status: Status::Fine,
                data: Some((data, address)),
            } => {
                self.data = (!data.is_route_back()).then_some(data.address);
                self.state = State::Open {
                    channel: *channel,
                    heartbeat: Heartbeat::Next(now + self.times.heartbeat),
                };
                self.news.push_back(News::Open(*address));
            }
            Frame::ConnectResponse { status, .. } => self.end(match status {
                Status::NoMoreConnections | Status::NoMoreUniqueConnections => Trouble::Full,
                other => Trouble::Refused(*other),
            }),
            Frame::DisconnectRequest { channel, .. } => self.does_not_know(*channel),
            Frame::Secured => self.end(Trouble::Secured),
            _ => {}
        }
    }

    /// The interface ends a tunnel that is not that of the hub, one from before it was
    /// started again perhaps. Then it can have it free.
    fn does_not_know(&mut self, channel: u8) {
        self.say(Frame::DisconnectResponse {
            channel,
            status: Status::NoSuchConnection,
        });
    }

    fn hear_open(&mut self, own: u8, frame: Frame, now: Instant) {
        match frame {
            Frame::TunnellingRequest {
                channel,
                sequence,
                cemi,
            } if channel == own => {
                if self.is_new(own, sequence, now) {
                    self.hear_telegram(cemi, now);
                }
            }
            Frame::TunnellingAck {
                channel,
                sequence,
                status,
            } if channel == own && sequence == self.next_out => {
                if status == Status::Fine {
                    self.has_arrived(now);
                } else {
                    self.repeat(own, now);
                }
            }
            Frame::ConnectionStateResponse { channel, status } if channel == own => {
                self.hear_heartbeat(own, status, now);
            }
            Frame::DisconnectRequest { channel, .. } if channel == own => {
                self.say(Frame::DisconnectResponse {
                    channel,
                    status: Status::Fine,
                });
                self.end(Trouble::Ended);
            }
            Frame::DisconnectRequest { channel, .. } => self.does_not_know(channel),
            _ => {}
        }
    }

    fn hear_leaving(&mut self, frame: &Frame) {
        match frame {
            Frame::ConnectResponse {
                channel,
                status: Status::Fine,
                ..
            } => self.goodbye(*channel),
            Frame::ConnectResponse { .. } | Frame::DisconnectResponse { .. } => self.over(),
            _ => {}
        }
    }

    /// Acknowledge the frame `sequence`. Returns whether it is one the hub has
    /// not heard yet.
    fn is_new(&mut self, channel: u8, sequence: u8, now: Instant) -> bool {
        if self.own.transport == Transport::Tcp {
            return true;
        }
        let is_new = sequence == self.next_in;
        if !is_new && sequence != self.next_in.wrapping_sub(1) {
            // It is not acknowledged and comes again. In between the missing
            // one should.
            self.missing.get_or_insert(now + 2 * self.times.ack);
            return false;
        }
        self.say_data(Frame::TunnellingAck {
            channel,
            sequence,
            status: Status::Fine,
        });
        if is_new {
            self.next_in = self.next_in.wrapping_add(1);
            self.missing = None;
        }
        is_new
    }

    fn hear_telegram(&mut self, cemi: Vec<u8>, now: Instant) {
        let confirmation = match Cemi::decode(&cemi) {
            Ok(Heard::Group(cemi)) if cemi.message == Message::Confirmation => cemi,
            _ => {
                self.news.push_back(News::Heard(cemi));
                return;
            }
        };
        let is_for = |telegram: &GroupTelegram| {
            // The interface may have put its own address in it.
            confirmation.telegram.destination.raw() == telegram.destination.raw()
                && confirmation.telegram.service == telegram.service
                && confirmation.telegram.payload == telegram.payload
        };
        let under_way = self.under_way.as_mut();
        let Some(under_way) = under_way.filter(|sent| is_for(&sent.telegram)) else {
            // Whoever wanted it has been told that nobody knows. Now somebody
            // does.
            if let Some((ticket, _)) = self.unconfirmed.take_if(|(_, late)| is_for(late)) {
                if !confirmation.failed {
                    self.news.push_back(News::Late(ticket));
                }
            }
            return;
        };
        let result = if confirmation.failed {
            Err(NotSent::NobodyTookIt)
        } else {
            Ok(())
        };
        if under_way.has_arrived {
            self.done(result, now);
        } else {
            under_way.confirmed = Some(result);
        }
    }

    /// The interface has the telegram that is under way.
    fn has_arrived(&mut self, now: Instant) {
        let Some(under_way) = self.under_way.as_mut().filter(|sent| !sent.has_arrived) else {
            return;
        };
        under_way.has_arrived = true;
        under_way.until = now + self.times.confirmation;
        let confirmed = under_way.confirmed.take();
        self.next_out = self.next_out.wrapping_add(1);
        if let Some(result) = confirmed {
            self.done(result, now);
        }
    }

    /// The telegram that is under way has come to its end.
    fn done(&mut self, result: Result<(), NotSent>, now: Instant) {
        if let Some(UnderWay {
            ticket, telegram, ..
        }) = self.under_way.take()
        {
            if result == Err(NotSent::NotConfirmed) {
                self.unconfirmed = Some((ticket, telegram));
            }
            self.news.push_back(match result {
                Ok(()) => News::Sent(ticket),
                Err(why) => News::NotSent(ticket, why),
            });
        }
        self.next(now);
    }

    /// The interface does not have the telegram that is under way.
    fn repeat(&mut self, channel: u8, now: Instant) {
        let Some(under_way) = self.under_way.as_mut().filter(|sent| !sent.has_arrived) else {
            return;
        };
        if under_way.is_repeated {
            self.lose(channel, Trouble::Lost);
            return;
        }
        under_way.is_repeated = true;
        under_way.until = now + self.times.ack;
        let cemi = under_way.cemi.clone();
        self.say_data(Frame::TunnellingRequest {
            channel,
            sequence: self.next_out,
            cemi,
        });
    }

    fn hear_heartbeat(&mut self, channel: u8, status: Status, now: Instant) {
        match status {
            Status::Fine => {
                let next = Heartbeat::Next(now + self.times.heartbeat);
                self.state = State::Open {
                    channel,
                    heartbeat: next,
                };
            }
            // There is nothing to say goodbye to.
            Status::NoSuchConnection => self.end(Trouble::Ended),
            Status::BusConnection => self.ask(channel, Trouble::BusGone, now),
            _ => self.ask(channel, Trouble::Lost, now),
        }
    }

    /// Ask whether the tunnel is there, unless that was often enough: then it
    /// ends with `trouble`.
    fn ask(&mut self, channel: u8, trouble: Trouble, now: Instant) {
        let times = match self.state {
            State::Open {
                heartbeat: Heartbeat::Asked { times, .. },
                ..
            } => times + 1,
            _ => 1,
        };
        if times > HEARTBEATS {
            self.lose(channel, trouble);
            return;
        }
        let until = now + self.times.answer;
        self.state = State::Open {
            channel,
            heartbeat: Heartbeat::Asked { until, times },
        };
        self.say(Frame::ConnectionStateRequest {
            channel,
            control: self.own,
        });
    }

    fn goodbye(&mut self, channel: u8) {
        self.say(Frame::DisconnectRequest {
            channel,
            control: self.own,
        });
    }

    /// The tunnel cannot be used any more. The interface is told, so that
    /// somebody else can have it.
    fn lose(&mut self, channel: u8, trouble: Trouble) {
        self.goodbye(channel);
        self.end(trouble);
    }

    /// Nothing can be sent or heard any more.
    pub fn broken(&mut self, trouble: Trouble) {
        self.end(trouble);
    }

    fn end(&mut self, trouble: Trouble) {
        self.give_up();
        self.state = State::Closed;
        self.news.push_back(News::Closed(trouble));
    }

    fn over(&mut self) {
        self.state = State::Closed;
        self.news.push_back(News::Over);
    }

    /// Nothing that waits goes out any more.
    fn give_up(&mut self) {
        self.missing = None;
        let under_way = self.under_way.take().map(|sent| sent.ticket);
        let waiting = self.waiting.drain(..).map(|(ticket, _)| ticket);
        let tickets = under_way.into_iter().chain(waiting);
        self.news
            .extend(tickets.map(|ticket| News::NotSent(ticket, NotSent::NoConnection)));
    }

    /// Give the tunnel back. [`News::Over`] says when that is done.
    pub fn close(&mut self, now: Instant) {
        let until = now + self.times.goodbye;
        match self.state {
            State::Open { channel, .. } => self.goodbye(channel),
            State::Asked { .. } => {}
            State::Leaving { .. } => return,
            State::Closed => return self.over(),
        }
        self.give_up();
        self.state = State::Leaving { until };
    }

    /// When something has to happen if nobody says anything until then.
    pub fn next_at(&self) -> Option<Instant> {
        let state = match self.state {
            State::Asked { until } | State::Leaving { until } => Some(until),
            State::Open { heartbeat, .. } => match heartbeat {
                Heartbeat::Next(at) => Some(at),
                Heartbeat::Asked { until, .. } => Some(until),
            },
            State::Closed => None,
        };
        let under_way = self.under_way.as_ref().map(|sent| sent.until);
        [state, under_way, self.missing].into_iter().flatten().min()
    }

    /// It is `now`: do what is due.
    pub fn due(&mut self, now: Instant) {
        let (channel, heartbeat) = match self.state {
            State::Asked { until } if until <= now => return self.end(Trouble::NoAnswer),
            State::Leaving { until } if until <= now => return self.over(),
            State::Open { channel, heartbeat } => (channel, heartbeat),
            _ => return,
        };
        if self.missing.is_some_and(|until| until <= now) {
            return self.lose(channel, Trouble::OutOfStep);
        }
        let late = self.under_way.as_ref().filter(|sent| sent.until <= now);
        match late.map(|sent| sent.has_arrived) {
            Some(true) => self.done(Err(NotSent::NotConfirmed), now),
            Some(false) => self.repeat(channel, now),
            None => {}
        }
        let is_due = match heartbeat {
            Heartbeat::Next(at) => at <= now,
            Heartbeat::Asked { until, .. } => until <= now,
        };
        if is_due && matches!(self.state, State::Open { .. }) {
            self.ask(channel, Trouble::Lost, now);
        }
    }
}

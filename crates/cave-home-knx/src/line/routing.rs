// SPDX-License-Identifier: Apache-2.0
//! The rules of routing (KNX specification 3/2/6 and 3/8/5), without a socket
//! and without a clock.
//!
//! There is no connection: whoever is in the group hears everything, and
//! nobody says that a telegram has arrived. So that slow routers can follow,
//! telegrams keep a distance, and a router that cannot follow asks for a pause.
//! How long the pauses become when many ask for one is as in xknx
//! (`xknx/io/routing.py`, MIT).

use super::tunnel::{News, Out};
use super::{NotSent, Trouble};
use crate::GroupTelegram;
use crate::cemi::{Cemi, Message};
use crate::knxip::Frame;
use std::collections::VecDeque;
use std::time::Duration;
use tokio::time::Instant;

/// From one telegram to the next: at most 50 in a second.
const DISTANCE: Duration = Duration::from_millis(20);
/// Calls for a pause that are closer together are one.
const SAME_CALL: Duration = Duration::from_millis(10);
/// What each further call adds to the pause at most.
const MORE_PAUSE: Duration = Duration::from_millis(50);
/// How long each call is remembered after the pause, and how fast they are
/// forgotten then.
const REMEMBERED: Duration = Duration::from_millis(100);
const FORGOTTEN: Duration = Duration::from_millis(5);
/// How long after a telegram the network may bring it back to the hub.
const ECHO: Duration = Duration::from_secs(2);

/// The part of the hub in routing.
#[derive(Debug)]
pub struct Routing {
    /// Draws a number from 0 to 1.
    lot: fn() -> f64,
    waiting: VecDeque<(u64, GroupTelegram)>,
    /// The next telegram does not go before.
    not_before: Option<Instant>,
    pause: Option<Pause>,
    /// How many calls for a pause there were lately, and the last one.
    calls: u32,
    last_call: Option<Instant>,
    /// What the hub has sent and may hear again.
    echoes: VecDeque<(Instant, Vec<u8>)>,
    pub out: VecDeque<Out>,
    pub news: VecDeque<News>,
}

#[derive(Debug, Clone, Copy)]
struct Pause {
    /// As long as it was asked for.
    asked: Instant,
    /// With what the lot has added.
    until: Instant,
}

impl Routing {
    pub const fn new(lot: fn() -> f64) -> Self {
        Self {
            lot,
            waiting: VecDeque::new(),
            not_before: None,
            pause: None,
            calls: 0,
            last_call: None,
            echoes: VecDeque::new(),
            out: VecDeque::new(),
            news: VecDeque::new(),
        }
    }

    pub fn send(&mut self, ticket: u64, telegram: GroupTelegram, now: Instant) {
        self.waiting.push_back((ticket, telegram));
        self.due(now);
    }

    pub fn hear(&mut self, frame: Frame, now: Instant) {
        match frame {
            Frame::RoutingIndication { cemi } => {
                self.forget_echoes(now);
                let own = self.echoes.iter().position(|(_, echo)| *echo == cemi);
                match own {
                    Some(place) => drop(self.echoes.remove(place)),
                    None => self.news.push_back(News::Heard(cemi)),
                }
            }
            Frame::RoutingBusy { wait, .. } => self.busy(wait, now),
            Frame::RoutingLostMessage { lost } => self.news.push_back(News::RouterLost(lost)),
            Frame::Secured => self.news.push_back(News::Secured),
            _ => {}
        }
    }

    fn forget_echoes(&mut self, now: Instant) {
        self.echoes.retain(|(sent, _)| now - *sent < ECHO);
    }

    /// A router asks for a pause of `wait`.
    fn busy(&mut self, wait: Duration, now: Instant) {
        let last = self.last_call.replace(now);
        match self.pause.filter(|pause| pause.until > now) {
            Some(pause) => {
                if last.is_some_and(|last| now - last > SAME_CALL) {
                    self.calls += 1;
                }
                if pause.asked >= now + wait {
                    return;
                }
            }
            None => self.calls = self.remembered(now),
        }
        let more = MORE_PAUSE * self.calls;
        let asked = now + wait;
        self.pause = Some(Pause {
            asked,
            until: asked + more.mul_f64((self.lot)().clamp(0.0, 1.0)),
        });
    }

    /// How many calls for a pause still count some time after it.
    fn remembered(&self, now: Instant) -> u32 {
        let since = self.pause.map_or(now, |pause| pause.until);
        let after = (now - since).saturating_sub(REMEMBERED * self.calls);
        let forgotten = after.as_millis() / FORGOTTEN.as_millis();
        self.calls
            .saturating_sub(u32::try_from(forgotten).unwrap_or(u32::MAX))
    }

    /// Nothing can be sent or heard any more.
    pub fn broken(&mut self, trouble: Trouble) {
        let waiting = self.waiting.drain(..);
        self.news
            .extend(waiting.map(|(ticket, _)| News::NotSent(ticket, NotSent::NoConnection)));
        self.news.push_back(News::Closed(trouble));
    }

    /// When the next telegram may go, if there is one.
    pub fn next_at(&self) -> Option<Instant> {
        self.waiting.front()?;
        let pause = self.pause.map(|pause| pause.until);
        // Without either it has gone already.
        self.not_before.max(pause)
    }

    pub fn due(&mut self, now: Instant) {
        while self.next_at().is_none_or(|at| at <= now) {
            let Some((ticket, telegram)) = self.waiting.pop_front() else {
                return;
            };
            let Ok(cemi) = Cemi::new(Message::Indication, telegram).encode() else {
                let news = News::NotSent(ticket, NotSent::TooLong);
                self.news.push_back(news);
                continue;
            };
            self.forget_echoes(now);
            self.echoes.push_back((now, cemi.clone()));
            let frame = Frame::RoutingIndication { cemi };
            self.out.push_back(Out { frame, to: None });
            self.news.push_back(News::Sent(ticket));
            self.not_before = Some(now + DISTANCE);
        }
    }
}

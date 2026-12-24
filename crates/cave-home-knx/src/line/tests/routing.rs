// SPDX-License-Identifier: Apache-2.0
//! The limits of routing (KNX specification 3/2/6 and 3/8/5): how fast
//! telegrams may follow each other, and what a router can ask for.

use super::{TestResult, ms, telegram};
use crate::cemi::{Cemi, Message};
use crate::knxip::Frame;
use crate::line::routing::Routing;
use crate::line::tunnel::News;
use crate::line::{NotSent, Trouble};
use std::time::Duration;
use tokio::time::Instant;

struct Talk {
    routing: Routing,
    begin: Instant,
    now: Instant,
}

impl Talk {
    /// Routing where the lot always falls on `lot`, from 0 to 1.
    fn new(lot: fn() -> f64) -> Self {
        let now = Instant::now();
        Self {
            routing: Routing::new(lot),
            begin: now,
            now,
        }
    }

    fn wants(&mut self, count: u16) -> TestResult {
        for number in 1..=count {
            self.routing
                .send(number.into(), telegram(number)?, self.now);
        }
        Ok(())
    }

    fn busy(&mut self, milliseconds: u64) {
        let frame = Frame::RoutingBusy {
            wait: ms(milliseconds),
            control: 0,
        };
        self.routing.hear(frame, self.now);
    }

    /// When the telegrams go out within the next `milliseconds`, counted from
    /// the begin of the test.
    fn times(&mut self, milliseconds: u64) -> Vec<Duration> {
        let end = self.now + ms(milliseconds);
        let mut times = Vec::new();
        loop {
            while self.routing.out.pop_front().is_some() {
                times.push(self.now - self.begin);
            }
            let Some(next) = self.routing.next_at().filter(|next| *next <= end) else {
                break;
            };
            self.now = self.now.max(next);
            self.routing.due(self.now);
        }
        self.now = end;
        times
    }
}

const fn never() -> f64 {
    0.0
}

const fn always() -> f64 {
    1.0
}

/// Fifty telegrams a second are the most.
#[test]
fn telegrams_follow_each_other_at_twenty_milliseconds() -> TestResult {
    let mut talk = Talk::new(never);
    talk.wants(4)?;
    assert_eq!(talk.times(1000), [ms(0), ms(20), ms(40), ms(60)]);
    let sent: Vec<News> = talk.routing.news.drain(..).collect();
    assert_eq!(sent, [1, 2, 3, 4].map(News::Sent));
    // After a rest the next one goes at once.
    talk.wants(1)?;
    assert_eq!(talk.times(10), [ms(1000)]);
    Ok(())
}

/// As an indication, because it is on the bus of routing with that.
#[test]
fn a_telegram_goes_out_as_an_indication() -> TestResult {
    let mut talk = Talk::new(never);
    talk.wants(1)?;
    let out = talk.routing.out.pop_front().map(|out| out.frame);
    let cemi = Cemi::new(Message::Indication, telegram(1)?).encode()?;
    assert_eq!(out, Some(Frame::RoutingIndication { cemi }));
    Ok(())
}

/// And up to fifty milliseconds more by lot, so that not everybody starts again at the
/// same time.
#[test]
fn a_router_that_is_busy_gets_its_pause() -> TestResult {
    for (lot, more) in [(never as fn() -> f64, 0), (always, 50)] {
        let mut talk = Talk::new(lot);
        talk.busy(100);
        talk.wants(2)?;
        assert_eq!(talk.times(1000), [ms(100 + more), ms(120 + more)]);
    }
    Ok(())
}

/// A shorter pause does not shorten the one there is, a longer one counts
/// from when it was asked for.
#[test]
fn the_longest_pause_counts() -> TestResult {
    let mut talk = Talk::new(never);
    talk.busy(100);
    talk.now += ms(5);
    talk.busy(20);
    talk.wants(1)?;
    assert_eq!(talk.times(1000), [ms(100)]);

    let mut talk = Talk::new(never);
    talk.busy(100);
    talk.now += ms(5);
    talk.busy(20);
    talk.now += ms(5);
    talk.busy(200);
    talk.wants(1)?;
    assert_eq!(talk.times(1000), [ms(210)]);
    Ok(())
}

/// Several calls for a pause within ten milliseconds are one, and each further one
/// makes it longer.
#[test]
fn many_calls_for_a_pause_make_it_longer_by_lot() -> TestResult {
    let mut talk = Talk::new(always);
    talk.busy(100);
    talk.now += ms(4);
    talk.busy(100);
    talk.now += ms(20);
    talk.busy(100);
    talk.now += ms(20);
    talk.busy(100);
    talk.wants(1)?;
    // The last call at 44, and three that count.
    assert_eq!(talk.times(1000), [ms(294)]);
    // After a rest nothing of it is left.
    talk.now += ms(10_000);
    let begin = talk.now - talk.begin;
    talk.busy(100);
    talk.wants(1)?;
    assert_eq!(talk.times(1000), [begin + ms(150)]);
    // A call that is over sooner than the pause, or with it, changes nothing, and
    // counts.
    for wait in [20, 80] {
        let mut talk = Talk::new(always);
        talk.busy(100);
        talk.now += ms(20);
        talk.busy(wait);
        talk.wants(1)?;
        assert_eq!(talk.times(130), [ms(150)], "{wait}");
        talk.now = talk.begin + ms(160);
        talk.busy(100);
        talk.wants(1)?;
        assert_eq!(talk.times(1000), [ms(160 + 100 + 150)], "{wait}");
    }
    Ok(())
}

/// The calls of a pause count for a tenth of a second each after it. Then one is
/// forgotten every five milliseconds.
#[test]
fn a_call_soon_after_a_pause_counts_more() -> TestResult {
    // Two calls, so the pause ends at 220 and is remembered until 420.
    for (after, calls) in [(230, 3), (420, 3), (424, 3), (425, 2), (430, 1), (600, 1)] {
        let mut talk = Talk::new(always);
        talk.busy(100);
        talk.now += ms(20);
        talk.busy(100);
        talk.now = talk.begin + ms(after);
        talk.busy(100);
        talk.wants(1)?;
        let expected = ms(after + 100 + 50 * calls);
        assert_eq!(talk.times(1000), [expected], "{after}");
    }
    Ok(())
}

#[test]
fn telegrams_of_others_are_heard_and_the_own_ones_are_not() -> TestResult {
    let mut talk = Talk::new(never);
    let own = Cemi::new(Message::Indication, telegram(1)?).encode()?;
    let echo = Frame::RoutingIndication { cemi: own.clone() };
    talk.wants(1)?;
    talk.routing.news.clear();
    talk.routing.hear(echo.clone(), talk.now);
    assert_eq!(talk.routing.news.pop_front(), None);
    // The same once more is somebody else's.
    talk.routing.hear(echo.clone(), talk.now);
    assert_eq!(
        talk.routing.news.pop_front(),
        Some(News::Heard(own.clone()))
    );
    // An echo comes at once, or never: the network does not bring it back.
    talk.now += ms(100);
    talk.wants(1)?;
    talk.routing.news.clear();
    talk.now += ms(3_000);
    talk.routing.hear(echo, talk.now);
    assert_eq!(talk.routing.news.pop_front(), Some(News::Heard(own)));
    Ok(())
}

#[test]
fn what_a_router_has_lost_and_what_is_secured_is_told() {
    let mut talk = Talk::new(never);
    talk.routing
        .hear(Frame::RoutingLostMessage { lost: 3 }, talk.now);
    talk.routing.hear(Frame::Secured, talk.now);
    let news: Vec<News> = talk.routing.news.drain(..).collect();
    assert_eq!(news, [News::RouterLost(3), News::Secured]);
}

#[test]
fn what_waits_when_the_network_goes_is_not_sent() -> TestResult {
    let mut talk = Talk::new(never);
    talk.wants(2)?;
    talk.routing.broken(Trouble::Ended);
    let news: Vec<News> = talk.routing.news.drain(..).collect();
    assert_eq!(
        news,
        [
            News::Sent(1),
            News::NotSent(2, NotSent::NoConnection),
            News::Closed(Trouble::Ended)
        ]
    );
    Ok(())
}

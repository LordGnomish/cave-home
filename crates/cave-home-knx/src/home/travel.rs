// SPDX-License-Identifier: Apache-2.0
//! Where a blind is while it moves, from the time it takes.
//!
//! Most blinds tell their position only when they stand, and many do not know
//! it. In between it is worked out as in xknx (`xknx/devices/travelcalculator.py`,
//! MIT), with two differences:
//!
//! - It is counted exactly and shown in whole numbers. xknx goes on from the whole
//!   number, so a blind that is moved a little many times a day is soon somewhere
//!   else.
//! - A blind that is sent to an end from nobody knows where is there after the time
//!   for the whole way. xknx takes it to be there at once.
//!
//! Positions are those of the bus: 0 is open, 100 is closed.

use std::cmp::Ordering;
use std::time::Duration;
use tokio::time::Instant;

/// What is so close to a whole number is that number: the rest is from counting.
const NOTHING: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    /// Where it leads.
    pub const fn end(self) -> u8 {
        match self {
            Self::Up => 0,
            Self::Down => 100,
        }
    }

    /// The way from `from` to `to`, if they are two places.
    pub fn between(from: f64, to: f64) -> Option<Self> {
        match to.total_cmp(&from) {
            Ordering::Less => Some(Self::Up),
            Ordering::Equal => None,
            Ordering::Greater => Some(Self::Down),
        }
    }
}

#[derive(Debug)]
pub struct Travel {
    /// From one end to the other.
    down: Duration,
    up: Duration,
    /// Where it stands, or where its way has begun.
    place: Option<f64>,
    /// What is shown for that, if it is not the same.
    shown: Option<u8>,
    way: Option<Way>,
    /// The way it went last.
    pub last: Option<Direction>,
}

#[derive(Debug, Clone, Copy)]
struct Way {
    direction: Direction,
    to: u8,
    since: Instant,
    until: Instant,
}

impl Travel {
    pub const fn new(down: Duration, up: Duration) -> Self {
        Self {
            down,
            up,
            place: None,
            shown: None,
            way: None,
            last: None,
        }
    }

    /// The blind says that it is at `position`.
    pub fn is_at(&mut self, position: u8, now: Instant) {
        let position = position.min(100);
        // One that stood is there; one that moved goes on, unless this is where
        // it wanted to go or behind it.
        let goes_on = |way: &Way| match way.direction {
            Direction::Up => position > way.to,
            Direction::Down => position < way.to,
        };
        let way = self.way.filter(|way| now < way.until && goes_on(way));
        self.place = Some(position.into());
        self.shown = None;
        self.way = way.map(|way| Way {
            since: now,
            until: now + self.time(position.into(), way.to.into()),
            ..way
        });
    }

    /// It begins to move to `to`, which it finds by itself.
    pub fn go_to(&mut self, to: u8, now: Instant) {
        let to = to.min(100);
        // From nowhere no way can be worked out.
        let from = self.exactly(now).unwrap_or_else(|| to.into());
        self.place = Some(from);
        self.shown = None;
        self.way = None;
        if let Some(direction) = Direction::between(from, to.into()) {
            self.begin(direction, to, self.time(from, to.into()), now);
        }
    }

    /// It begins to move to its end in this `direction`.
    pub fn leave(&mut self, direction: Direction, now: Instant) {
        let to = direction.end();
        if self.exactly(now).is_some() {
            return self.go_to(to, now);
        }
        // It may have been at the other end.
        let whole = self.time((100 - to).into(), to.into());
        self.begin(direction, to, whole, now);
    }

    fn begin(&mut self, direction: Direction, to: u8, time: Duration, now: Instant) {
        self.last = Some(direction);
        self.way = Some(Way {
            direction,
            to,
            since: now,
            until: now + time,
        });
    }

    /// It stops where it is.
    pub fn stop(&mut self, now: Instant) {
        self.place = self.exactly(now);
        self.way = None;
    }

    /// It stands, and as near as anybody can see that is at `place`.
    pub const fn looks_like(&mut self, place: u8) {
        self.shown = Some(place);
    }

    /// Nothing is known any more.
    pub const fn forget(&mut self) {
        self.place = None;
        self.shown = None;
        self.way = None;
        self.last = None;
    }

    pub fn exactly(&self, now: Instant) -> Option<f64> {
        let Some(way) = self.way else {
            return self.place;
        };
        if now >= way.until {
            return Some(way.to.into());
        }
        let gone = (now - way.since).as_secs_f64() * 100.0;
        self.place.map(|from| match way.direction {
            Direction::Up => from - gone / self.up.as_secs_f64(),
            Direction::Down => from + gone / self.down.as_secs_f64(),
        })
    }

    /// The same in a whole number.
    pub fn position(&self, now: Instant) -> Option<u8> {
        let position = self.exactly(now)?;
        Some(self.shown.unwrap_or((position + NOTHING) as u8))
    }

    /// How long it takes from `from` to `to`.
    pub fn time(&self, from: f64, to: f64) -> Duration {
        let whole = if to > from { self.down } else { self.up };
        whole.mul_f64((to - from).abs() / 100.0)
    }

    fn way(&self, now: Instant) -> Option<Way> {
        self.way.filter(|way| now < way.until)
    }

    /// Which way it moves, if it does.
    pub fn moving(&self, now: Instant) -> Option<Direction> {
        self.way(now).map(|way| way.direction)
    }

    /// Where it goes, if it moves.
    pub fn goes_to(&self, now: Instant) -> Option<u8> {
        self.way(now).map(|way| way.to)
    }

    /// When it is there.
    pub fn arrives_at(&self, now: Instant) -> Option<Instant> {
        self.way(now).map(|way| way.until)
    }
}

// SPDX-License-Identifier: Apache-2.0
// Portions of xknx (MIT): copyright Julius Mittenzwei, Matthias Alphart, Marvin Wichmann and the authors of xknx
//! Where a blind is while it moves, from the time it takes.
//!
//! Most blinds tell their position only when they stand, and many do not know
//! it. In between it is worked out as in xknx (`xknx/devices/travelcalculator.py`,
//! MIT). Positions are those of the bus: 0 is open, 100 is closed.

use std::time::Duration;
use tokio::time::Instant;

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
}

#[derive(Debug)]
pub struct Travel {
    /// From one end to the other.
    down: Duration,
    up: Duration,
    /// Where it was, and when.
    known: Option<(u8, Instant)>,
    /// Where it goes, if it moves.
    target: Option<u8>,
    /// The way it went last.
    pub last: Option<Direction>,
}

impl Travel {
    pub const fn new(down: Duration, up: Duration) -> Self {
        Self {
            down,
            up,
            known: None,
            target: None,
            last: None,
        }
    }

    /// The blind says that it is at `position`.
    pub fn is_at(&mut self, position: u8, now: Instant) {
        let position = position.min(100);
        // One that stood is there; one that moved goes on, unless this is where
        // it wanted to go or behind it.
        let goes_on = match (self.moving(now), self.target) {
            (Some(Direction::Up), Some(target)) => position > target,
            (Some(Direction::Down), Some(target)) => position < target,
            _ => false,
        };
        if !goes_on {
            self.target = None;
        }
        self.known = Some((position, now));
    }

    /// It begins to move to `target`.
    pub fn go_to(&mut self, target: u8, now: Instant) {
        let target = target.min(100);
        // From nowhere no way can be worked out.
        let from = self.position(now).unwrap_or(target);
        self.known = Some((from, now));
        self.target = (target != from).then_some(target);
        self.last = match target.cmp(&from) {
            std::cmp::Ordering::Less => Some(Direction::Up),
            std::cmp::Ordering::Equal => self.last,
            std::cmp::Ordering::Greater => Some(Direction::Down),
        };
    }

    /// It stops where it is.
    pub fn stop(&mut self, now: Instant) {
        if let Some(position) = self.position(now) {
            self.known = Some((position, now));
        }
        self.target = None;
    }

    /// Nothing is known any more.
    pub const fn forget(&mut self) {
        self.known = None;
        self.target = None;
        self.last = None;
    }

    pub fn position(&self, now: Instant) -> Option<u8> {
        let (from, since) = self.known?;
        let Some(target) = self.target else {
            return Some(from);
        };
        let whole = self.time(from, target);
        let gone = now - since;
        if gone >= whole {
            return Some(target);
        }
        let way = f64::from(target) - f64::from(from);
        let position = f64::from(from) + way * gone.as_secs_f64() / whole.as_secs_f64();
        Some(position as u8)
    }

    /// How long it takes from `from` to `target`.
    pub fn time(&self, from: u8, target: u8) -> Duration {
        let whole = if target > from { self.down } else { self.up };
        whole * u32::from(target.abs_diff(from)) / 100
    }

    /// Which way it moves, if it does.
    pub fn moving(&self, now: Instant) -> Option<Direction> {
        self.last
            .filter(|_| self.target.is_some() && self.position(now) != self.target)
    }

    /// When it is where it goes, if it moves.
    pub fn arrives_at(&self, now: Instant) -> Option<Instant> {
        self.moving(now)?;
        let ((from, since), target) = (self.known?, self.target?);
        Some(since + self.time(from, target))
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Blinds, shutters and awnings.
//!
//! What a cover shows and does is as in Home Assistant
//! (`components/knx/cover.py` and `components/cover/__init__.py`, release
//! 2026.5.2) and in xknx (`xknx/devices/cover.py`, MIT). On the bus 0 is open
//! and 100 is closed; in the home it is the other way round.

use super::point::{Heard, Point, Say, bit, percent, say_bit, say_percent};
use super::thing::{Answer, Refusal, Thing, Wish, attributes};
use super::travel::{Direction, Travel};
use crate::installation::{Cover, Sync};
use crate::{GroupAddress, GroupService, GroupTelegram};
use cave_home_hub::Attributes;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// How often the home hears where a blind is while it moves.
const STEP: Duration = Duration::from_secs(1);

const OPEN: u8 = 0;
const CLOSED: u8 = 100;

/// `CoverEntityFeature` of Home Assistant.
const CAN_OPEN_AND_CLOSE: u8 = 1 | 2;
const CAN_SET_POSITION: u8 = 4;
const CAN_STOP: u8 = 8;
const CAN_STEP: u8 = 16 | 32 | 64;
const CAN_SET_TILT: u8 = 128;
const CAN_STOP_TILT: u8 = 64;

pub struct Blind {
    config: Cover,
    /// Where it is told to go.
    target: Point<u8>,
    /// Where it says that it is.
    position: Point<u8>,
    angle: Point<u8>,
    travel: Travel,
    /// Where the hub wants it to go with the next up or down it sends.
    wanted: Option<u8>,
    /// When the hub stops it, because it cannot find its place itself.
    stop_at: Option<Instant>,
    /// When the home hears of it next.
    tell_at: Option<Instant>,
    /// Whether it was opened last, and not closed.
    was_opened: bool,
}

impl Blind {
    pub fn new(config: Cover) -> Self {
        let position = Point::heard(config.position_state.clone(), percent);
        let target = Point::new(
            config.position.clone(),
            crate::installation::Groups::default(),
            percent,
        );
        let angle = Point::new(config.angle.clone(), config.angle_state.clone(), percent);
        Self {
            travel: Travel::new(config.time_down, config.time_up),
            config,
            target,
            position,
            angle,
            wanted: None,
            stop_at: None,
            tell_at: None,
            was_opened: true,
        }
    }

    /// `position` as it is on the bus, or back.
    const fn turned(position: u8, is_inverted: bool) -> u8 {
        if is_inverted {
            100 - position
        } else {
            position
        }
    }

    fn can_stop(&self) -> bool {
        !(self.config.stop.is_empty() && self.config.short.is_empty())
    }

    fn features(&self) -> u8 {
        let mut features = CAN_OPEN_AND_CLOSE;
        if self.can_stop() {
            features |= CAN_STOP | CAN_SET_POSITION;
        }
        if self.target.is_there() {
            features |= CAN_SET_POSITION;
        }
        if !self.config.short.is_empty() {
            features |= CAN_STEP;
        }
        if self.angle.is_there() {
            features |= CAN_SET_TILT;
            if self.can_stop() {
                features |= CAN_STOP_TILT;
            }
        }
        features
    }

    /// The bit for `direction` on the bus.
    fn bit(&self, direction: Direction) -> bool {
        (direction == Direction::Down) != self.config.invert_updown
    }

    fn step(&self, direction: Direction) -> Answer {
        let to = self.config.short.first().ok_or(Refusal::NotSupported)?;
        Ok(vec![Say::write(to, say_bit(self.bit(direction)))])
    }

    /// Go to one of the ends.
    fn end(&mut self, end: u8) -> Answer {
        if let Some(to) = self.config.long.first() {
            self.wanted = None;
            let direction = if end == CLOSED {
                Direction::Down
            } else {
                Direction::Up
            };
            return Ok(vec![Say::write(to, say_bit(self.bit(direction)))]);
        }
        self.say_position(end)
    }

    fn say_position(&self, position: u8) -> Answer {
        let to = self.target.target().ok_or(Refusal::NotSupported)?;
        let position = Self::turned(position, self.config.invert_position);
        Ok(vec![Say::write(to, say_percent(position))])
    }

    fn go_to(&mut self, position: u8, now: Instant) -> Answer {
        if self.target.target().is_some() {
            return self.say_position(position);
        }
        if position == OPEN || position == CLOSED {
            return self.end(position);
        }
        if !self.can_stop() {
            return Err(Refusal::NotSupported);
        }
        // Up or down, and a stop after the time it takes.
        let from = self.travel.position(now);
        let from = from.ok_or(Refusal::NotNow(
            "nobody knows yet where it is; open or close it once to its end",
        ))?;
        let to = self.config.long.first().ok_or(Refusal::NotSupported)?;
        let direction = match position.cmp(&from) {
            std::cmp::Ordering::Less => Direction::Up,
            std::cmp::Ordering::Equal => return Ok(Vec::new()),
            std::cmp::Ordering::Greater => Direction::Down,
        };
        self.wanted = Some(position);
        Ok(vec![Say::write(to, say_bit(self.bit(direction)))])
    }

    fn stop(&self) -> Answer {
        if let Some(to) = self.config.stop.first() {
            return Ok(vec![Say::write(to, say_bit(true))]);
        }
        // A step in the way it goes stops it. If nobody knows the way, any step
        // does.
        self.step(self.travel.last.unwrap_or(Direction::Down))
    }

    fn say_angle(&self, angle: u8) -> Answer {
        let to = self.angle.target().ok_or(Refusal::NotSupported)?;
        let angle = Self::turned(angle, self.config.invert_angle);
        Ok(vec![Say::write(to, say_percent(angle))])
    }

    fn tilt(&self, angle: u8, direction: Direction) -> Answer {
        if self.angle.target().is_some() {
            self.say_angle(angle)
        } else {
            self.step(direction)
        }
    }

    /// `_get_toggle_function` of Home Assistant.
    fn toggle(&mut self, now: Instant) -> Answer {
        let moving = self.travel.moving(now);
        if moving.is_some() && self.can_stop() {
            return self.stop();
        }
        let position = self.travel.position(now);
        let opens = if position == Some(CLOSED) || moving == Some(Direction::Down) {
            true
        } else if position == Some(OPEN) || moving == Some(Direction::Up) {
            false
        } else {
            !self.was_opened
        };
        self.end(if opens { OPEN } else { CLOSED })
    }

    /// Up or down was said.
    fn moves(&mut self, direction: Direction, is_own: bool, now: Instant) {
        // Somebody else may come between the wish and the telegram.
        let wanted = if is_own { self.wanted.take() } else { None };
        let was_to_stop = self.stop_at.take().is_some();
        let end = match direction {
            Direction::Up => OPEN,
            Direction::Down => CLOSED,
        };
        // On its way there already, perhaps to a place that it finds itself. One
        // that the hub was to stop goes to the end now.
        let is_on_its_way = self.travel.moving(now) == Some(direction);
        if is_on_its_way && wanted.is_none() && !was_to_stop {
            return;
        }
        self.goes(wanted.unwrap_or(end), now);
        let arrival = self.travel.arrives_at(now);
        self.stop_at = arrival.filter(|_| wanted.is_some());
    }

    fn goes(&mut self, target: u8, now: Instant) {
        self.travel.go_to(target, now);
        self.note_direction(now);
        self.tell_at = Some(now + STEP);
    }

    fn note_direction(&mut self, now: Instant) {
        if let Some(direction) = self.travel.moving(now) {
            self.was_opened = direction == Direction::Up;
        }
    }
}

impl Thing for Blind {
    fn groups(&self) -> Vec<GroupAddress> {
        let Cover {
            long, short, stop, ..
        } = &self.config;
        let plain = [long, short, stop].into_iter();
        let plain = plain.flat_map(|groups| groups.0.iter().copied());
        plain
            .chain(self.target.groups())
            .chain(self.position.groups())
            .chain(self.angle.groups())
            .collect()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        let position = self.position.question(Sync::DEFAULT);
        let angle = self.angle.question(Sync::DEFAULT);
        position.into_iter().chain(angle).collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, is_own: bool, now: Instant) -> Heard {
        let mut heard = Heard::default();
        if telegram.service == GroupService::Read {
            return heard;
        }
        let address = telegram.destination;
        if self.config.long.has(address) {
            match bit(&telegram.payload) {
                Some(value) => {
                    let is_down = value != self.config.invert_updown;
                    let direction = if is_down {
                        Direction::Down
                    } else {
                        Direction::Up
                    };
                    self.moves(direction, is_own, now);
                    heard.is_news = true;
                }
                None => heard.is_unfit = true,
            }
        }
        if self.config.stop.has(address) || self.config.short.has(address) {
            self.stop_at = None;
            self.travel.stop(now);
            heard.is_news = true;
        }
        let target = self.target.hear(telegram);
        if let (true, Some(position)) = (target.news(), self.target.value) {
            self.stop_at = None;
            self.goes(Self::turned(position, self.config.invert_position), now);
        }
        let position = self.position.hear(telegram);
        if let (true, Some(position)) = (position.news(), self.position.value) {
            let position = Self::turned(position, self.config.invert_position);
            self.travel.is_at(position, now);
        }
        heard
            .and(target)
            .and(position)
            .and(self.angle.hear(telegram))
    }

    fn shown(&self, now: Instant) -> (Option<String>, Attributes) {
        let position = self.travel.position(now);
        let state = match (self.travel.moving(now), position) {
            (Some(Direction::Up), _) => Some("opening"),
            (Some(Direction::Down), _) => Some("closing"),
            (None, Some(CLOSED)) => Some("closed"),
            (None, Some(_)) => Some("open"),
            (None, None) => None,
        };
        let features = self.features();
        let can_tilt = features & (CAN_STEP | CAN_SET_TILT) != 0;
        let usual = if can_tilt { Some("blind") } else { None };
        let class = self.config.device_class.or(usual);
        let is_closed = position.map(|position| position == CLOSED);
        let angle = self
            .angle
            .value
            .map(|angle| 100 - Self::turned(angle, self.config.invert_angle));
        let attributes = attributes([
            ("device_class", class.map(Value::from)),
            ("supported_features", Some(json!(features))),
            ("is_closed", Some(json!(is_closed))),
            (
                "current_position",
                position.map(|position| json!(100 - position)),
            ),
            ("current_tilt_position", angle.map(Value::from)),
        ]);
        (state.map(str::to_owned), attributes)
    }

    fn wish(&mut self, wish: &Wish, now: Instant) -> Answer {
        match wish {
            Wish::Open => self.end(OPEN),
            Wish::Close => self.end(CLOSED),
            Wish::Stop => self.stop(),
            Wish::Toggle => self.toggle(now),
            Wish::Position(position) => self.go_to(100 - (*position).min(100), now),
            Wish::OpenTilt => self.tilt(OPEN, Direction::Up),
            Wish::CloseTilt => self.tilt(CLOSED, Direction::Down),
            Wish::TiltPosition(position) => self.say_angle(100 - (*position).min(100)),
            Wish::ToggleTilt => {
                let angle = self.angle.value;
                let angle = angle.map(|angle| Self::turned(angle, self.config.invert_angle));
                if angle == Some(CLOSED) {
                    self.tilt(OPEN, Direction::Up)
                } else {
                    self.tilt(CLOSED, Direction::Down)
                }
            }
            _ => Err(Refusal::NotSupported),
        }
    }

    fn next_at(&self, now: Instant) -> Option<Instant> {
        let tell = self
            .tell_at
            .map(|at| self.travel.arrives_at(now).map_or(now, |end| at.min(end)));
        [self.stop_at, tell].into_iter().flatten().min()
    }

    fn due(&mut self, now: Instant) -> Vec<Say> {
        self.tell_at = self
            .tell_at
            .filter(|_| self.travel.moving(now).is_some())
            .map(|at| if at <= now { now + STEP } else { at });
        if self.stop_at.is_some_and(|at| at <= now) {
            self.stop_at = None;
            return self.stop().unwrap_or_default();
        }
        Vec::new()
    }

    fn forget(&mut self) {
        self.travel.forget();
        self.target.value = None;
        self.position.value = None;
        self.angle.value = None;
        self.wanted = None;
        self.stop_at = None;
        self.tell_at = None;
    }
}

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
use cave_home_hub::feature::cover as can;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// How often the home hears where a blind is while it moves.
const STEP: Duration = Duration::from_secs(1);

const OPEN: u8 = 0;
const CLOSED: u8 = 100;

pub struct Blind {
    config: Cover,
    /// Where it is told to go.
    target: Point<u8>,
    /// Where it says that it is.
    position: Point<u8>,
    angle: Point<u8>,
    travel: Travel,
    /// Where the hub wants it to go with the up or down it has sent last, if
    /// that is no end.
    wanted: Option<u8>,
    /// How many times up and down the hub has said that are not on the bus yet.
    asked: usize,
    /// Where and when the hub stops it, because it cannot find its place itself.
    stop: Option<(u8, Instant)>,
    /// The hub has said that it is to stop at this place, and that is not on the
    /// bus yet.
    stopping: Option<u8>,
    /// Whether it is asked where it is when it should be there.
    is_to_tell: bool,
    /// When the home hears of it next.
    tell_at: Option<Instant>,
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
            asked: 0,
            stop: None,
            stopping: None,
            is_to_tell: false,
            tell_at: None,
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

    fn features(&self) -> u32 {
        let mut features = can::OPEN | can::CLOSE;
        if self.can_stop() {
            features |= can::STOP | can::SET_POSITION;
        }
        if self.target.is_there() {
            features |= can::SET_POSITION;
        }
        if !self.config.short.is_empty() {
            features |= can::OPEN_TILT | can::CLOSE_TILT | can::STOP_TILT;
        }
        if self.angle.is_there() {
            features |= can::SET_TILT_POSITION;
            if self.can_stop() {
                features |= can::STOP_TILT;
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
        Ok(vec![Say::each(to, say_bit(self.bit(direction)))])
    }

    /// Go to one of the ends.
    fn end(&mut self, end: u8, now: Instant) -> Answer {
        if let Some(to) = self.config.long.first() {
            let direction = if end == CLOSED {
                Direction::Down
            } else {
                Direction::Up
            };
            return Ok(self.long(to, direction, None, now));
        }
        self.say_position(end)
    }

    /// Say up or down, on the way to `wanted` or to the end.
    fn long(
        &mut self,
        to: GroupAddress,
        direction: Direction,
        wanted: Option<u8>,
        now: Instant,
    ) -> Vec<Say> {
        self.wanted = wanted;
        self.asked += 1;
        // A stop behind this would stop it. If this does not come through, that
        // is still to be said.
        if let Some(place) = self.stopping.take() {
            self.stop = Some((place, now));
        }
        vec![Say::write(to, say_bit(self.bit(direction)))]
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
            return self.end(position, now);
        }
        if !self.can_stop() {
            return Err(Refusal::NotSupported);
        }
        // Up or down, and a stop after the time it takes.
        let from = self.travel.position(now);
        let from = from.ok_or_else(|| {
            let why = "nobody knows yet where it is; open or close it once to its end";
            Refusal::Unsuitable(why.to_owned())
        })?;
        let to = self.config.long.first().ok_or(Refusal::NotSupported)?;
        let direction = match position.cmp(&from) {
            std::cmp::Ordering::Less => Direction::Up,
            // It is just there, on its way past or about to go.
            std::cmp::Ordering::Equal if self.asked > 0 || self.travel.moving(now).is_some() => {
                return self.stop();
            }
            std::cmp::Ordering::Equal => return Ok(Vec::new()),
            std::cmp::Ordering::Greater => Direction::Down,
        };
        Ok(self.long(to, direction, Some(position), now))
    }

    fn stop(&self) -> Answer {
        if let Some(to) = self.config.stop.first() {
            return Ok(vec![Say::each(to, say_bit(true))]);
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

    /// Up or down was said.
    fn moves(&mut self, direction: Direction, is_own: bool, now: Instant) {
        self.stopping = None;
        let was_to_stop = self.stop.take().is_some();
        // On its way there already, perhaps to a place that it finds itself. One
        // that the hub was to stop goes to the end now.
        let is_on_its_way = self.travel.moving(now) == Some(direction);
        let wanted = self.wanted.filter(|_| is_own);
        if is_on_its_way && wanted.is_none() && !was_to_stop {
            return;
        }
        let from = self.travel.position(now);
        self.goes(direction.end(), now);
        // It may have been there while the command was on its way. If there is a
        // newer one, that is the one for it.
        self.stop = wanted.map(|place| (place, self.is_at(place, from, direction, now)));
    }

    /// When it is at `place`, if it is at `from` now and goes in `direction`.
    /// That is now if it has passed it.
    fn is_at(&self, place: u8, from: Option<u8>, direction: Direction, now: Instant) -> Instant {
        let is_ahead = |from: &u8| match direction {
            Direction::Up => place < *from,
            Direction::Down => place > *from,
        };
        let from = from.filter(is_ahead);
        from.map_or(now, |from| now + self.travel.time(from, place))
    }

    fn goes(&mut self, target: u8, now: Instant) {
        self.travel.go_to(target, now);
        self.tell_at = Some(now + STEP);
        self.is_to_tell = self.position.is_there();
    }

    /// When the hub stops it. A stop behind an up or down that is still on its
    /// way would stop that.
    fn stops_at(&self) -> Option<Instant> {
        let stop = self.stop.filter(|_| self.asked == 0);
        stop.map(|(_, at)| at)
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
            let place = self.stop.take().map(|(place, _)| place);
            let place = self.stopping.take().or(place);
            self.is_to_tell = false;
            self.travel.stop(now);
            // As near as anybody can tell it is where it was to stop.
            let at = self.travel.position(now);
            if let Some(place) = place.filter(|place| at.is_some_and(|at| at.abs_diff(*place) < 2))
            {
                self.travel.is_at(place, now);
            }
            heard.is_news = true;
            // Where that is it knows best.
            heard.check.extend(self.position.state());
        }
        let target = self.target.hear(telegram);
        if let (true, Some(position)) = (target.news(), self.target.value) {
            self.goes(Self::turned(position, self.config.invert_position), now);
        }
        let position = self.position.hear(telegram);
        if let (true, Some(position)) = (position.news(), self.position.value) {
            let position = Self::turned(position, self.config.invert_position);
            self.travel.is_at(position, now);
            let arrival = self.travel.arrives_at(now);
            self.is_to_tell &= arrival.is_some();
            // It is quicker or slower than the file says.
            if let (Some((place, _)), Some(direction)) = (self.stop, self.travel.last) {
                self.stop = Some((place, self.is_at(place, Some(position), direction, now)));
            }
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
        let can_tilt = features & (can::OPEN_TILT | can::SET_TILT_POSITION) != 0;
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
            Wish::Open => self.end(OPEN, now),
            Wish::Close => self.end(CLOSED, now),
            Wish::Stop => self.stop(),
            Wish::Position(position) => self.go_to(100 - (*position).min(100), now),
            Wish::OpenTilt => self.tilt(OPEN, Direction::Up),
            Wish::CloseTilt => self.tilt(CLOSED, Direction::Down),
            Wish::TiltPosition(position) => self.say_angle(100 - (*position).min(100)),
            _ => Err(Refusal::NotSupported),
        }
    }

    fn next_at(&self, now: Instant) -> Option<Instant> {
        let tell = self
            .tell_at
            .map(|at| self.travel.arrives_at(now).map_or(now, |end| at.min(end)));
        [self.stops_at(), tell].into_iter().flatten().min()
    }

    fn due(&mut self, now: Instant) -> Vec<Say> {
        self.tell_at = self
            .tell_at
            .filter(|_| self.travel.moving(now).is_some())
            .map(|at| if at <= now { now + STEP } else { at });
        if self.stops_at().is_some_and(|at| at <= now) {
            self.stopping = self.stop.take().map(|(place, _)| place);
            return self.stop().unwrap_or_default();
        }
        // It should be there. Something may have been in its way.
        if self.is_to_tell && self.travel.moving(now).is_none() {
            self.is_to_tell = false;
            return self
                .position
                .state()
                .map(Say::question)
                .into_iter()
                .collect();
        }
        Vec::new()
    }

    fn is_over(&mut self, group: GroupAddress) {
        if self.config.long.first() == Some(group) {
            self.asked = self.asked.saturating_sub(1);
        }
    }

    fn once_more(&self) -> Vec<Say> {
        if self.stopping.is_some() {
            self.stop().unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    fn last_words(&self) -> Vec<Say> {
        if self.stop.is_some() || self.stopping.is_some() {
            self.stop().unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    fn gives_up(&mut self, _now: Instant) -> bool {
        self.stopping.take().is_some()
    }

    fn forget(&mut self) {
        self.travel.forget();
        self.target.value = None;
        self.position.value = None;
        self.angle.value = None;
        self.wanted = None;
        self.asked = 0;
        self.stop = None;
        self.stopping = None;
        self.tell_at = None;
    }
}

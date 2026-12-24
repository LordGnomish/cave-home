// SPDX-License-Identifier: Apache-2.0
//! Blinds, shutters and awnings.
//!
//! What a cover shows and does is as in Home Assistant
//! (`components/knx/cover.py` and `components/cover/entity.py`) and in xknx
//! (`xknx/devices/cover.py`, MIT). On the bus 0 is open and 100 is closed; in the
//! home it is the other way round.
//!
//! How a blind gets to a place that it does not find by itself is written anew (see
//! [`home`](super)). There are two more differences. An answer to a question is no
//! command here. In xknx it is one: a panel at the wall that asks which way a blind
//! went last has it go there in the home. And a place is assumed after a break of the
//! connection as well; there it is only after a restart. How a garage, a gate or a door
//! stands is not assumed.

use super::point::{Content, Heard, Point, Say, bit, percent, say_bit, say_percent};
use super::thing::{Answer, Refusal, Thing, Voice, Wish, Words, attributes};
use super::travel::{Direction, Travel};
use crate::installation::Cover;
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

/// Two places that are closer than this are one: nobody can see a difference.
const NEAR: f64 = 2.0;

/// What leads into the house.
const ENTRANCES: [&str; 3] = ["door", "garage", "gate"];

pub struct Blind {
    config: Cover,
    /// Where it is told to go.
    target: Point<u8>,
    /// Where it says that it is.
    position: Point<u8>,
    angle: Point<u8>,
    travel: Travel,
    /// Whether the bus has said where it is or goes since there is a connection. Before
    /// that the home goes by what it knew, and somebody may have moved it since.
    is_told: bool,
    /// Whether it was sent on its way or stopped alone the last time, and not together
    /// with others.
    is_alone: bool,
    /// Where it is to go with the up or down that the line has from the hub, if that
    /// is no end.
    wanted: Option<u8>,
    /// How many times up and down the hub has said that are not on the bus yet.
    asked: usize,
    /// Where and when the hub stops it, because it cannot find its place itself. No
    /// place is wherever it is then. This and [`again`](Self::again) stay until
    /// something newer is on the bus.
    stop: Option<(Option<u8>, Instant)>,
    /// What the hub has said that is late already, and is not on the bus yet.
    saying: Option<Saying>,
    /// It has not come to this place, and is to go there again.
    again: Option<u8>,
    /// Whether it is asked where it is when it should be there.
    is_to_tell: bool,
    /// When the home hears of it next.
    tell_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
enum Saying {
    /// To stop, at `place` if it is not just anywhere.
    Stop {
        place: Option<u8>,
        /// Somebody wants that. Otherwise it is there, and has to.
        is_order: bool,
    },
    /// To go on to this place.
    Go(u8),
}

impl Saying {
    const fn is_order(self) -> bool {
        matches!(self, Self::Stop { is_order: true, .. })
    }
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
            is_told: false,
            is_alone: false,
            wanted: None,
            asked: 0,
            stop: None,
            saying: None,
            again: None,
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

    fn is_an_entrance(&self) -> bool {
        let class = self.config.device_class;
        class.is_some_and(|class| ENTRANCES.contains(&class))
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

    fn step(&self, direction: Direction) -> Result<Say, Refusal> {
        let to = self.config.short.first().ok_or(Refusal::NotSupported)?;
        let value = say_bit(self.bit(direction));
        Ok(Say::some(Content::Each, to, value))
    }

    /// Go to one of the ends.
    fn end(&mut self, end: u8, now: Instant) -> Result<Say, Refusal> {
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

    /// Say up or down, on the way to `place` or to the end.
    fn long(
        &mut self,
        to: GroupAddress,
        direction: Direction,
        place: Option<u8>,
        now: Instant,
    ) -> Say {
        self.asked += 1;
        self.puts_off(now);
        let content = place.map_or(Content::Whole, Content::Way);
        Say::some(content, to, say_bit(self.bit(direction)))
    }

    /// Something newer is to be said. What the hub was about to say by itself would
    /// come behind that, and is needed only if that does not come through.
    fn puts_off(&mut self, now: Instant) {
        match self.saying.take() {
            Some(Saying::Stop {
                place,
                is_order: false,
            }) => self.stop = Some((place, now)),
            Some(Saying::Go(place)) => self.again = Some(place),
            Some(Saying::Stop { is_order: true, .. }) | None => {}
        }
    }

    fn say_position(&self, position: u8) -> Result<Say, Refusal> {
        let to = self.target.target().ok_or(Refusal::NotSupported)?;
        let position = Self::turned(position, self.config.invert_position);
        Ok(Say::write(to, say_percent(position)))
    }

    fn go_to(&mut self, position: u8, now: Instant) -> Result<Say, Refusal> {
        if self.target.target().is_some() {
            return self.say_position(position);
        }
        if position == OPEN || position == CLOSED {
            return self.end(position, now);
        }
        if !self.can_stop() {
            return Err(Refusal::NotSupported);
        }
        // Up or down, and a stop after the time it takes. Which of them, and
        // whether that is needed at all, shows when it is its turn.
        let from = self.travel.exactly(now);
        let from = from.ok_or_else(|| {
            let why = "nobody knows yet where it is; open or close it once to its end";
            Refusal::Unsuitable(why.to_owned())
        })?;
        let to = self.config.long.first().ok_or(Refusal::NotSupported)?;
        let direction = Direction::between(from, position.into()).unwrap_or(Direction::Down);
        let is_here = if self.travel.moving(now).is_some() {
            (from - f64::from(position)).abs() < NEAR
        } else {
            self.travel.position(now) == Some(position)
        };
        let say = self.long(to, direction, Some(position), now);
        Ok(say.urgent_if(is_here))
    }

    /// The turn of the up or down that is to bring it to `place` has come: what
    /// is it by now?
    fn way_to(&mut self, place: u8, say: Say, voice: Voice, now: Instant) -> Option<Say> {
        let Some(from) = self.travel.exactly(now) else {
            return Some(say);
        };
        let direction = Direction::between(from, place.into());
        let distance = (from - f64::from(place)).abs();
        let is_stop = self.travel.moving(now).is_some() && distance < NEAR;
        let stands_there = self.travel.position(now) == Some(place);
        if let Some(direction) = direction.filter(|_| !(is_stop || stands_there)) {
            let value = say_bit(self.bit(direction));
            return Some(Say { value, ..say });
        }
        self.asked = self.asked.saturating_sub(1);
        self.saying = is_stop.then_some(Saying::Stop {
            place: Some(place),
            is_order: voice == Voice::Order,
        });
        self.say_stop().ok().filter(|_| is_stop)
    }

    fn say_stop(&self) -> Result<Say, Refusal> {
        let step = || self.step(self.travel.last.unwrap_or(Direction::Down));
        let say = match self.config.stop.first() {
            Some(to) => Say::write(to, say_bit(true)),
            // A step in the way it goes stops it. If nobody knows the way, any
            // step does.
            None => step()?,
        };
        Ok(Say {
            content: Content::Stop,
            is_urgent: true,
            ..say
        })
    }

    /// Somebody wants it to stop, wherever it is.
    fn halt(&mut self, now: Instant) -> Result<Say, Refusal> {
        let say = self.say_stop()?;
        self.puts_off(now);
        self.saying = Some(Saying::Stop {
            place: None,
            is_order: true,
        });
        Ok(say)
    }

    /// Send it to `place`, where it was to go before.
    fn go_again(&mut self, place: u8, now: Instant) -> Option<Say> {
        self.again = None;
        self.saying = None;
        let say = self.go_to(place, now).ok()?;
        self.saying = Some(Saying::Go(place));
        Some(say.urgent_if(true))
    }

    fn say_angle(&self, angle: u8) -> Result<Say, Refusal> {
        let to = self.angle.target().ok_or(Refusal::NotSupported)?;
        let angle = Self::turned(angle, self.config.invert_angle);
        Ok(Say::write(to, say_percent(angle)))
    }

    fn tilt(&self, angle: u8, direction: Direction) -> Result<Say, Refusal> {
        if self.angle.target().is_some() {
            self.say_angle(angle)
        } else {
            self.step(direction)
        }
    }

    const fn is_stopping(&self) -> bool {
        matches!(self.saying, Some(Saying::Stop { .. }))
    }

    /// Whether what `voice` has said about its way is not for it: since that was
    /// wanted it was sent another one.
    const fn is_wrong_way(&self, voice: Voice) -> bool {
        match voice {
            Voice::Outdated => true,
            Voice::Neighbour => self.is_alone,
            // The hub had given it to the interface before that.
            Voice::Own => !matches!(self.saying, Some(Saying::Go(_))),
            Voice::Other | Voice::Order => false,
        }
    }

    /// The place to which it comes only with the help of the hub, as long as it is
    /// not there.
    fn place_to_find(&self) -> Option<u8> {
        match self.saying {
            Some(Saying::Stop { place, .. }) => place,
            Some(Saying::Go(place)) => Some(place),
            None => self
                .again
                .or_else(|| self.stop.and_then(|(place, _)| place)),
        }
    }

    /// Where it is in the end if nobody says anything more.
    fn goal(&self, now: Instant) -> Option<u8> {
        let goes_to = || self.travel.goes_to(now);
        let place = self.place_to_find().or_else(goes_to);
        place.or_else(|| self.travel.position(now))
    }

    /// `voice` has said up or down, to this one alone or to others as well.
    fn moves(&mut self, direction: Direction, is_alone: bool, voice: Voice, now: Instant) {
        let is_wrong = self.is_wrong_way(voice);
        if is_wrong && self.travel.moving(now) == Some(direction) {
            return;
        }
        let goal = self.goal(now);
        self.travel.leave(direction, now);
        // It may have been there while the command was on its way.
        let wanted = self.wanted.filter(|_| voice.is_own() && !is_wrong);
        self.stop = wanted.map(|place| (Some(place), self.is_at(place, direction, now)));
        // It stood somewhere, and nobody knows where.
        if goal.is_none() && is_wrong {
            self.stop = Some((None, now));
        }
        let goal = goal.filter(|goal| is_wrong && *goal != direction.end());
        self.goes(goal, is_alone || is_wrong, now);
    }

    /// It was sent on its way, alone or not. If that was the wrong one, it is to go on
    /// to this place then.
    fn goes(&mut self, again: Option<u8>, is_alone: bool, now: Instant) {
        self.tell_at = Some(now + STEP);
        self.is_to_tell = self.position.is_there();
        // What the hub had to say by itself was about the way it went before. What
        // somebody wants comes behind this.
        self.saying = self.saying.filter(|saying| saying.is_order());
        self.is_alone = is_alone;
        self.again = again;
    }

    /// `voice` has said that it is to stop, to this one alone or to others as well.
    fn stops(&mut self, is_alone: bool, voice: Voice, now: Instant) {
        // One of its own may be late as well: it was to stop another way then.
        let is_wrong = self.is_wrong_way(voice) && !self.is_stopping();
        let is_moving = self.travel.moving(now).is_some();
        let goal = self.goal(now).filter(|_| is_wrong && is_moving);
        self.is_alone = is_alone || is_wrong;
        let place = self.place_to_find();
        self.saying = None;
        self.stop = None;
        self.is_to_tell = false;
        self.travel.stop(now);
        self.again = goal;
        // As near as anybody can tell it is where it was to stop.
        let at = self.travel.exactly(now);
        let is_near = |place: &u8| at.is_some_and(|at| (at - f64::from(*place)).abs() < NEAR);
        if let Some(place) = place.filter(is_near) {
            self.travel.looks_like(place);
        }
    }

    /// When it is at `place`, if it goes in `direction` from now on. That is now
    /// if it has passed it.
    fn is_at(&self, place: u8, direction: Direction, now: Instant) -> Instant {
        let place = f64::from(place);
        let from = self.travel.exactly(now);
        let from = from.filter(|from| Direction::between(*from, place) == Some(direction));
        from.map_or(now, |from| now + self.travel.time(from, place))
    }

    /// When the hub stops it. A stop behind an up or down that is still on its
    /// way would stop that, and one is enough.
    fn stops_at(&self) -> Option<Instant> {
        let stop = self.stop.filter(|_| self.asked == 0 && !self.is_stopping());
        stop.map(|(_, at)| at)
    }

    /// Where it is to go again now. A newer command may still come through.
    fn goes_again(&self) -> Option<u8> {
        self.again
            .filter(|_| self.asked == 0 && !self.is_stopping())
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

    fn questions(&self) -> Vec<GroupAddress> {
        let states = [self.position.state(), self.angle.state()];
        states.into_iter().flatten().collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, voice: Voice, now: Instant) -> Heard {
        let mut heard = Heard::default();
        // An answer tells what was said last, and moves nothing.
        let is_command = telegram.service == GroupService::Write;
        let address = telegram.destination;
        // Its own address is the first one of each kind, and others listen to the rest as
        // well. What the hub has said for another thing is not for this one alone.
        let is_meant =
            |own: Option<GroupAddress>| own == Some(address) && voice != Voice::Neighbour;
        if is_command && self.config.long.has(address) {
            match bit(&telegram.payload) {
                Some(value) => {
                    let is_down = value != self.config.invert_updown;
                    let direction = if is_down {
                        Direction::Down
                    } else {
                        Direction::Up
                    };
                    let is_alone = is_meant(self.config.long.first());
                    self.is_told = true;
                    self.moves(direction, is_alone, voice, now);
                    heard.is_news = true;
                }
                None => heard.is_unfit = true,
            }
        }
        if is_command && (self.config.stop.has(address) || self.config.short.has(address)) {
            let own = [&self.config.stop, &self.config.short];
            let is_alone = own.into_iter().any(|groups| is_meant(groups.first()));
            self.stops(is_alone, voice, now);
            heard.is_news = true;
            // Where that is it knows best.
            heard.check.extend(self.position.state());
        }
        let target = self.target.hear(telegram);
        if let (true, Some(position)) = (target.news(), self.target.value) {
            let position = Self::turned(position, self.config.invert_position);
            if is_command {
                let is_wrong = self.is_wrong_way(voice);
                let goal = self.goal(now);
                let goal = goal.filter(|goal| is_wrong && *goal != position);
                self.stop = None;
                self.travel.go_to(position, now);
                let is_alone = is_meant(self.target.target());
                self.goes(goal, is_alone || is_wrong, now);
            } else if self.travel.position(now).is_none()
                || (!self.is_told && self.travel.moving(now).is_none())
            {
                self.travel.is_at(position, now);
            }
            self.is_told = true;
        }
        let position = self.position.hear(telegram);
        if let (true, Some(position)) = (position.news(), self.position.value) {
            let position = Self::turned(position, self.config.invert_position);
            self.is_told = true;
            self.travel.is_at(position, now);
            let arrival = self.travel.arrives_at(now);
            self.is_to_tell &= arrival.is_some();
            // It is quicker or slower than the file says.
            if let (Some((Some(place), _)), Some(direction)) = (self.stop, self.travel.last) {
                self.stop = Some((Some(place), self.is_at(place, direction, now)));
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
        // Home Assistant shows these with the slats of every cover that goes to an angle.
        let has_angle = self.angle.is_there();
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
            ("open_tilt_position", has_angle.then(|| json!(100 - OPEN))),
            (
                "closed_tilt_positions",
                has_angle.then(|| json!([100 - CLOSED])),
            ),
            ("assumed_state", (!self.is_told).then_some(true.into())),
        ]);
        (state.map(str::to_owned), attributes)
    }

    fn wish(&mut self, wish: &Wish, now: Instant) -> Answer {
        let say = match wish {
            Wish::Open => self.end(OPEN, now),
            Wish::Close => self.end(CLOSED, now),
            Wish::Stop => self.halt(now),
            Wish::Position(position) => self.go_to(100 - (*position).min(100), now),
            Wish::OpenTilt => self.tilt(OPEN, Direction::Up),
            Wish::CloseTilt => self.tilt(CLOSED, Direction::Down),
            Wish::TiltPosition(position) => self.say_angle(100 - (*position).min(100)),
            _ => Err(Refusal::NotSupported),
        };
        say.map(|say| vec![say])
    }

    fn next_at(&self, now: Instant) -> Option<Instant> {
        let tell = self
            .tell_at
            .map(|at| self.travel.arrives_at(now).map_or(now, |end| at.min(end)));
        let again = self.goes_again().map(|_| now);
        [self.stops_at(), tell, again].into_iter().flatten().min()
    }

    fn due(&mut self, now: Instant) -> Vec<Say> {
        self.tell_at = self
            .tell_at
            .filter(|_| self.travel.moving(now).is_some())
            .map(|at| if at <= now { now + STEP } else { at });
        if self.stops_at().is_some_and(|at| at <= now) {
            let place = self.stop.take().and_then(|(place, _)| place);
            let is_order = false;
            self.saying = Some(Saying::Stop { place, is_order });
            return self.say_stop().into_iter().collect();
        }
        if let Some(place) = self.goes_again() {
            return self.go_again(place, now).into_iter().collect();
        }
        // It should be there. Something may have been in its way.
        if self.is_to_tell && self.travel.moving(now).is_none() {
            self.is_to_tell = false;
            let question = self.position.state().map(Say::question);
            return question.into_iter().collect();
        }
        Vec::new()
    }

    fn say_now(&mut self, say: Say, voice: Voice, now: Instant) -> Option<Say> {
        // Somebody may have said something else since the hub had to say this: what
        // stops one movement would stop the next one as well.
        let is_needed = voice == Voice::Order
            || match say.content {
                Content::Stop => self.is_stopping(),
                _ => matches!(self.saying, Some(Saying::Go(_))),
            };
        if !is_needed {
            self.is_over(say.to);
            return None;
        }
        let Content::Way(place) = say.content else {
            self.wanted = None;
            return Some(say);
        };
        self.wanted = Some(place);
        self.way_to(place, say, voice, now)
    }

    fn is_over(&mut self, group: GroupAddress) {
        if self.config.long.first() == Some(group) {
            self.asked = self.asked.saturating_sub(1);
        }
    }

    fn once_more(&mut self, lost: &Say, now: Instant) -> Option<Say> {
        match (self.saying?, lost.content) {
            (Saying::Stop { .. }, Content::Stop) => self.say_stop().ok(),
            (Saying::Go(place), Content::Whole | Content::Way(_)) => self.go_again(place, now),
            _ => None,
        }
    }

    fn gives_up(&mut self, now: Instant) -> Option<Words> {
        let is_moving = self.travel.moving(now).is_some();
        match self.saying.take()? {
            // It goes on to where it was to go before, and is stopped there.
            Saying::Stop { .. } if self.stop.is_some() || !is_moving => None,
            Saying::Stop { .. } => {
                Some(("nothing has taken the stop for", "— it goes on to its end"))
            }
            Saying::Go(_) => Some((
                "nothing has taken the command for",
                "— it is not where somebody wanted it",
            )),
        }
    }

    fn last_words(&self) -> Vec<Say> {
        if self.stop.is_some() || self.is_stopping() {
            self.say_stop().into_iter().collect()
        } else {
            Vec::new()
        }
    }

    fn forget(&mut self, now: Instant) {
        // Whoever wanted something that was not on the bus yet is told that.
        self.saying = self.saying.filter(|saying| !saying.is_order());
        // Nobody can stop it now, so it goes on to its end. It comes back if there is
        // a way to say so in time.
        // One that stands is left where it is: it may be long ago that somebody wanted
        // it elsewhere.
        let is_moving = self.travel.moving(now).is_some();
        self.again = self.place_to_find().filter(|_| is_moving);
        // Whether a way into the house is closed is no guess: somebody may open it at
        // the wall until there is a connection again.
        if !is_moving && self.is_an_entrance() {
            self.travel = Travel::new(self.config.time_down, self.config.time_up);
        }
        self.is_told = false;
        self.wanted = None;
        self.asked = 0;
        self.stop = None;
        self.saying = None;
        self.is_to_tell = false;
        self.tell_at = None;
    }

    fn is_back(&mut self, now: Instant) -> Option<(GroupAddress, Words)> {
        if self.travel.moving(now).is_some() {
            self.tell_at = Some(now + STEP);
            return None;
        }
        self.again.take()?;
        let group = self.say_stop().ok()?.to;
        let words = (
            "nobody could stop",
            "without a connection — it has gone on to its end",
        );
        Some((group, words))
    }
}

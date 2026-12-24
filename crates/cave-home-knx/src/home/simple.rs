// SPDX-License-Identifier: Apache-2.0
//! Things with one value: switches, sensors and scenes
//! (`components/knx/{switch,sensor,binary_sensor,scene}.py`, release 2026.5.2).

use super::point::{Content, Heard, Point, Say, bit, byte, say_bit, say_byte};
use super::thing::{Answer, Refusal, Thing, Voice, Wish, attributes, on_or_off};
use crate::dpt::dpt17;
use crate::installation::{Groups, Sync};
use crate::value::{Reading, ValueType};
use crate::{GroupAddress, GroupService, GroupTelegram, IndividualAddress};
use cave_home_hub::{Attributes, Clock};
use serde_json::{Value, json};
use std::time::Duration;
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};
use tokio::time::Instant;

pub struct Switch {
    /// As it is on the bus.
    value: Point<bool>,
    invert: bool,
    /// Whether it tells others on the bus who ask.
    answers: bool,
    device_class: Option<&'static str>,
}

impl Switch {
    pub const fn new(
        address: Groups,
        state: Groups,
        invert: bool,
        answers: bool,
        device_class: Option<&'static str>,
    ) -> Self {
        Self {
            value: Point::new(address, state, bit),
            invert,
            answers,
            device_class,
        }
    }
}

impl Thing for Switch {
    fn groups(&self) -> Vec<GroupAddress> {
        self.value.groups().collect()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        self.value.question(Sync::DEFAULT).into_iter().collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, voice: Voice, _now: Instant) -> Heard {
        let mut heard = self.value.hear(telegram);
        let asked = telegram.service == GroupService::Read && self.answers && !voice.is_own();
        if let (true, Some(to), Some(value)) = (asked, self.value.target(), self.value.value) {
            if to.raw() == telegram.destination.raw() {
                heard.say.push(Say {
                    service: GroupService::Response,
                    ..Say::write(to, say_bit(value))
                });
            }
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        let is_on = self.value.value.map(|value| value != self.invert);
        let class = self.device_class.map(Value::from);
        (is_on.map(on_or_off), attributes([("device_class", class)]))
    }

    fn wish(&mut self, wish: &Wish, _now: Instant) -> Answer {
        let is_on = match wish {
            Wish::On { .. } => true,
            Wish::Off => false,
            _ => return Err(Refusal::NotSupported),
        };
        let to = self.value.target().ok_or(Refusal::NotSupported)?;
        Ok(vec![Say::write(to, say_bit(is_on != self.invert))])
    }

    fn forget(&mut self, _now: Instant) {
        self.value.value = None;
    }
}

/// Everything that is a number or a text. What the bytes mean is read with the
/// type from the file.
pub struct Sensor {
    from: Groups,
    kind: ValueType,
    sync: Sync,
    /// What does not change: its unit and its classes.
    words: Attributes,
    value: Option<(Reading, IndividualAddress)>,
}

impl Sensor {
    pub fn new(
        from: Groups,
        kind: ValueType,
        sync: Sync,
        words: [(&str, Option<String>); 3],
    ) -> Self {
        Self {
            from,
            kind,
            sync,
            words: attributes(words.map(|(name, word)| (name, word.map(Value::from)))),
            value: None,
        }
    }
}

impl Thing for Sensor {
    fn groups(&self) -> Vec<GroupAddress> {
        self.from.0.clone()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        self.from
            .first()
            .map(|group| (group, self.sync))
            .into_iter()
            .collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, _voice: Voice, _now: Instant) -> Heard {
        let mut heard = Heard::default();
        if telegram.service != GroupService::Read {
            if let Ok(value) = self.kind.read(&telegram.payload) {
                self.value = Some((value, telegram.source));
                heard.is_news = true;
            } else {
                heard.is_unfit = true;
                if self.kind.is_missing(&telegram.payload) {
                    self.value = None;
                    heard.is_news = true;
                }
            }
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        let mut shown = self.words.clone();
        let Some((value, source)) = &self.value else {
            return (None, shown);
        };
        shown.insert("source".to_owned(), json!(source.to_string()));
        (Some(value.to_string()), shown)
    }

    fn forget(&mut self, _now: Instant) {
        self.value = None;
    }
}

pub struct BinarySensor {
    /// As it is on the bus.
    value: Point<bool>,
    invert: bool,
    sync: Sync,
    /// It is off again after this time: it only tells that something begins.
    reset_after: Option<Duration>,
    reset_at: Option<Instant>,
    device_class: Option<&'static str>,
    source: Option<IndividualAddress>,
}

impl BinarySensor {
    pub fn new(
        state: Groups,
        invert: bool,
        sync: Sync,
        reset_after: Option<Duration>,
        device_class: Option<&'static str>,
    ) -> Self {
        Self {
            value: Point::heard(state, bit),
            invert,
            sync,
            reset_after,
            reset_at: None,
            device_class,
            source: None,
        }
    }

    fn is_on(&self) -> Option<bool> {
        self.value.value.map(|value| value != self.invert)
    }
}

impl Thing for BinarySensor {
    fn groups(&self) -> Vec<GroupAddress> {
        self.value.groups().collect()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        self.value.question(self.sync).into_iter().collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, _voice: Voice, now: Instant) -> Heard {
        let heard = self.value.hear(telegram);
        if heard.news() {
            self.source = Some(telegram.source);
            self.reset_at = self.reset_after.map(|time| now + time);
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        let source = self.source.map(|source| json!(source.to_string()));
        let class = self.device_class.map(Value::from);
        let attributes = attributes([("device_class", class), ("source", source)]);
        (self.is_on().map(on_or_off), attributes)
    }

    fn next_at(&self, _now: Instant) -> Option<Instant> {
        self.reset_at
    }

    fn due(&mut self, now: Instant) -> Vec<Say> {
        if self.reset_at.is_some_and(|at| at <= now) {
            self.reset_at = None;
            self.value.value = Some(self.invert);
        }
        Vec::new()
    }

    fn forget(&mut self, _now: Instant) {
        self.value.value = None;
        self.reset_at = None;
        self.source = None;
    }
}

pub struct Scene {
    clock: Clock,
    to: Groups,
    /// From 1 to 64.
    number: u8,
    /// When it was called last.
    called: Option<OffsetDateTime>,
}

impl Scene {
    pub const fn new(to: Groups, number: u8, clock: Clock) -> Self {
        Self {
            clock,
            to,
            number,
            called: None,
        }
    }
}

impl Thing for Scene {
    fn groups(&self) -> Vec<GroupAddress> {
        self.to.0.clone()
    }

    fn questions(&self) -> Vec<(GroupAddress, Sync)> {
        Vec::new()
    }

    fn hear(&mut self, telegram: &GroupTelegram, _voice: Voice, _now: Instant) -> Heard {
        let mut heard = Heard::default();
        if telegram.service == GroupService::Read {
            return heard;
        }
        match byte(&telegram.payload) {
            // With the upper bits set the devices are to learn the scene.
            Some(called) if dpt17::decode(&[called]) == Ok(self.number) => {
                self.called = Some(self.clock.now().to_offset(UtcOffset::UTC));
                heard.is_news = true;
            }
            Some(_) => {}
            None => heard.is_unfit = true,
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        // As Python writes a moment, which is what Home Assistant shows.
        let format = format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]+00:00"
        );
        let called = self.called.and_then(|called| called.format(&format).ok());
        (called, Attributes::new())
    }

    fn wish(&mut self, wish: &Wish, _now: Instant) -> Answer {
        let number = dpt17::encode(self.number).map_err(|_| Refusal::NotSupported)?;
        let to = self.to.first().ok_or(Refusal::NotSupported)?;
        match wish {
            Wish::Activate => Ok(vec![Say::some(Content::Each, to, say_byte(number))]),
            _ => Err(Refusal::NotSupported),
        }
    }

    /// When it was called is no less true without the bus.
    fn forget(&mut self, _now: Instant) {}
}

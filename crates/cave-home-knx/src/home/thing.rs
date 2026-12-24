// SPDX-License-Identifier: Apache-2.0
//! What all things in the home have in common.

use super::point::{Heard, Say};
use crate::installation::{Kind, Sync};
use crate::{GroupAddress, GroupTelegram};
use cave_home_hub::command::{Color, HvacMode};
use cave_home_hub::{Attributes, Clock};
use serde_json::Value;
use std::num::NonZeroU8;
use tokio::time::Instant;

/// What somebody wants of a thing.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    On {
        brightness: Option<NonZeroU8>,
        color: Option<Color>,
    },
    Off,
    Open,
    Close,
    Stop,
    /// From 0, closed, to 100, open, as Home Assistant counts.
    Position(u8),
    OpenTilt,
    CloseTilt,
    TiltPosition(u8),
    Temperature {
        degrees: f64,
        mode: Option<HvacMode>,
    },
    Mode(HvacMode),
    Preset(String),
    /// Call a scene.
    Activate,
}

impl Wish {
    /// On, as the thing likes.
    pub const ON: Self = Self::On {
        brightness: None,
        color: None,
    };
}

/// Why a wish is not one that can be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The thing has no such function.
    NotSupported,
    /// It has, and not for this value or not at the moment. This says why, in a
    /// sentence of its own.
    Unsuitable(String),
}

pub type Answer = Result<Vec<Say>, Refusal>;

/// What the log says about a thing: before its name, and behind it.
pub type Words = (&'static str, &'static str);

/// Who has said something on the bus, as one of the things sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    /// Another device, somebody at the wall, or the hub for somebody who wants
    /// something of another thing.
    Other,
    /// The hub for somebody who has wanted something of another thing, and
    /// meanwhile somebody has wanted something newer of this one.
    Outdated,
    /// The hub, because another thing had to say it by itself.
    Neighbour,
    /// The hub, because somebody wants something of this thing.
    Order,
    /// The hub, because this thing had to say it by itself.
    Own,
}

impl Voice {
    /// Whether it was the hub for this thing.
    pub const fn is_own(self) -> bool {
        matches!(self, Self::Order | Self::Own)
    }
}

/// One entity of the home.
pub trait Thing: Send {
    /// The groups it wants to hear.
    fn groups(&self) -> Vec<GroupAddress>;

    /// The groups it wants to be asked, and when.
    fn questions(&self) -> Vec<(GroupAddress, Sync)>;

    /// `voice` has said `telegram`.
    fn hear(&mut self, telegram: &GroupTelegram, voice: Voice, now: Instant) -> Heard;

    /// Its state and its attributes. `None` for the state is one nobody knows.
    fn shown(&self, now: Instant) -> (Option<String>, Attributes);

    /// What to send so that `wish` comes true.
    ///
    /// # Errors
    /// It cannot, and nothing is to be sent.
    fn wish(&mut self, _wish: &Wish, _now: Instant) -> Answer {
        Err(Refusal::NotSupported)
    }

    /// When something happens to it by itself.
    fn next_at(&self, _now: Instant) -> Option<Instant> {
        None
    }

    /// It is `now`: do what is due. Returns what is to be sent.
    fn due(&mut self, _now: Instant) -> Vec<Say> {
        Vec::new()
    }

    /// It is the turn of `say`, which somebody wants of it ([`Voice::Order`]) or
    /// which it has to say by itself ([`Voice::Own`]). Since then some time has
    /// gone by: what is to be said now? `None` if that is nothing any more.
    fn say_now(&mut self, say: Say, _voice: Voice, _now: Instant) -> Option<Say> {
        Some(say)
    }

    /// What it wanted to say to `group` was on the bus, or will not be.
    fn is_over(&mut self, _group: GroupAddress) {}

    /// `lost`, which was [urgent](Say::is_urgent), did not get to the bus. What of
    /// it is still to be said?
    fn once_more(&mut self, _lost: &Say, _now: Instant) -> Option<Say> {
        None
    }

    /// And that did not help. Returns what somebody has to know.
    fn gives_up(&mut self, _now: Instant) -> Option<Words> {
        None
    }

    /// What is to be said when the hub ends, because nobody will say it later.
    fn last_words(&self) -> Vec<Say> {
        Vec::new()
    }

    /// The bus is gone: whatever was known may be another way now.
    fn forget(&mut self, now: Instant);

    /// The bus is there again. Returns what somebody has to know if it is too
    /// late now for something it was to say in the meantime, and the group.
    fn is_back(&mut self, _now: Instant) -> Option<(GroupAddress, Words)> {
        None
    }
}

/// The thing that `kind` describes, in a home that goes by `clock`.
pub fn thing(kind: Kind, clock: &Clock) -> Box<dyn Thing> {
    match kind {
        Kind::Light(light) => Box::new(super::light::Lamp::new(*light)),
        Kind::Switch {
            address,
            state,
            invert,
            answers,
            device_class,
        } => Box::new(super::simple::Switch::new(
            address,
            state,
            invert,
            answers,
            device_class,
        )),
        Kind::Cover(cover) => Box::new(super::cover::Blind::new(*cover)),
        Kind::Climate(climate) => Box::new(super::climate::Thermostat::new(*climate)),
        Kind::Sensor {
            state,
            value,
            sync,
            unit,
            device_class,
            state_class,
        } => {
            let words = [
                ("unit_of_measurement", unit),
                ("device_class", device_class.map(str::to_owned)),
                ("state_class", state_class.map(str::to_owned)),
            ];
            Box::new(super::simple::Sensor::new(state, value, sync, words))
        }
        Kind::BinarySensor {
            state,
            invert,
            sync,
            reset_after,
            device_class,
        } => Box::new(super::simple::BinarySensor::new(
            state,
            invert,
            sync,
            reset_after,
            device_class,
        )),
        Kind::Scene { address, number } => {
            Box::new(super::simple::Scene::new(address, number, clock.clone()))
        }
    }
}

pub fn on_or_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// Attributes from names and values. Those without a value are left out.
pub fn attributes<const N: usize>(all: [(&str, Option<Value>); N]) -> Attributes {
    let there = all.into_iter();
    there
        .filter_map(|(name, value)| Some((name.to_owned(), value?)))
        .collect()
}

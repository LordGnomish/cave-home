// SPDX-License-Identifier: Apache-2.0
//! What a device has done in the last day, week or month, as its page shows it.
//!
//! Whoever remembers it makes a [`Recent`]; this crate has no clock and no
//! history. [`wanted`] says what to ask about a device, and [`is_on`] which of
//! its states count as on. The drawing is in `page/past.rs`.

use crate::area::Domain;
use crate::viewmodel::{self, EntityState};

/// How long the time is that a page looks back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Span {
    /// The hour of now and the 23 before.
    #[default]
    Day,
    /// Today and the six days before.
    Week,
    /// Today and the 29 days before.
    Month,
}

impl Span {
    pub const ALL: [Self; 3] = [Self::Day, Self::Week, Self::Month];

    /// The word for it in an address.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    /// The span that `word` in an address stands for.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|span| span.word() == word)
    }
}

/// What a page shows about the past of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    /// The number a sensor says.
    Number,
    /// A number that a device says besides its state: the attribute with this
    /// name.
    Attribute(&'static str),
    /// When it was on and off, or open and closed.
    OnAndOff,
}

/// What there is to show about the past of a device of `domain`. `None` for
/// what has none: a scene, a camera, and a sensor that says words. Nobody can
/// say in advance what stands in those.
#[must_use]
pub fn wanted(domain: Domain, state: &EntityState) -> Option<Wanted> {
    match domain {
        Domain::Light
        | Domain::Switch
        | Domain::Fan
        | Domain::Lock
        | Domain::Cover
        | Domain::MediaPlayer => Some(Wanted::OnAndOff),
        // Who is at home is not remembered, and is not asked about either.
        Domain::BinarySensor => {
            (state.text("device_class") != Some("presence")).then_some(Wanted::OnAndOff)
        }
        Domain::Climate => Some(Wanted::Attribute("current_temperature")),
        // One that does not answer at the moment still has its unit.
        Domain::Sensor => {
            let is_number = state.number("value").is_some() || state.text("unit").is_some();
            is_number.then_some(Wanted::Number)
        }
        Domain::Camera | Domain::Scene => None,
    }
}

/// Whether a device of `domain` counted as on when its state was `state`, or
/// as open or unlocked. `None` if nobody knew.
#[must_use]
pub fn is_on(domain: Domain, state: &str) -> Option<bool> {
    let state = EntityState::on_off(state);
    let is_known = state.can_be_reached() && state.has_state();
    is_known.then(|| viewmodel::is_active(domain, &state))
}

/// What a device did in the last time. All times are in milliseconds since
/// 1970.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recent {
    /// The unit of a number.
    pub unit: Option<String>,
    /// For how many milliseconds each point of the line stands. With 0 the
    /// points are what the device has said, and each counts until the next.
    pub step: i64,
    /// The line of a number, empty for what is none.
    pub line: Vec<Point>,
    /// The hours of a day, and the days of a week or a month, without a gap
    /// between them. The last one is not over yet.
    pub parts: Vec<Part>,
    /// When it was on and off, for a day.
    pub pieces: Vec<Piece>,
    /// Whether the pieces are wider than the device was on.
    pub is_rough: bool,
    /// The end of what is known.
    pub to: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub at: i64,
    /// `None` where a gap begins.
    pub value: Option<Range>,
}

/// A number in a time: its average, the smallest and the largest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub mean: f64,
    pub smallest: f64,
    pub largest: f64,
}

/// An hour or a day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub from: i64,
    pub to: i64,
    pub number: Option<Range>,
    /// By how much a meter has grown, `None` for what is none.
    pub growth: Option<f64>,
    pub on: Option<On>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct On {
    /// How often it was switched on.
    pub times: u32,
    /// For how many milliseconds it was on.
    pub lasted: i64,
}

/// A time in which something was on, or off. Where nobody knows there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub from: i64,
    pub to: i64,
    pub is_on: bool,
}

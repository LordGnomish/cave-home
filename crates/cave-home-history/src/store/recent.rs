// SPDX-License-Identifier: Apache-2.0
//! The last day, week, month or year of one thing, in whole hours, days or
//! months of the home, as a page draws it.
//!
//! [`Page`](super::Page) has everything about an entity and the states in their
//! own words. Here is one number, or whether something was on, with what it did
//! in each part of the time. Whoever asks says which states count as on.

use super::history::History;
use super::page::{POINTS, Span, Stretch};
use super::query::{Point, Statistics};
use super::value::{part, split};
use super::window::Meter;
use super::zone::Period;
use std::sync::Arc;

/// The most pieces of the bar of a day: five minutes for each.
const PIECES: usize = 288;

/// Which states count as on (`true`) and as off, and which say nothing.
pub type IsOn<'a> = &'a dyn Fn(&str) -> Option<bool>;

/// One thing in the last hours, days or months.
#[derive(Debug, Clone, PartialEq)]
pub struct Recent {
    /// When the first of the [`parts`](Self::parts) begins.
    pub from: i64,
    pub to: i64,
    pub unit: Option<Arc<str>>,
    /// For how many milliseconds each point of the line stands, as in
    /// [`Series`](super::Series).
    pub step: i64,
    /// Empty if it is no number. It has 300 points at most.
    pub line: Vec<Point>,
    /// The hours, days or months, all of them and in their order. The last one
    /// is not over yet.
    pub parts: Vec<Part>,
    /// When it was on and off, for a time that is made of hours. Two of them
    /// that follow each other are never the same, and there are 288 at most.
    pub pieces: Vec<Piece>,
    /// Whether something was on and off so often that the pieces are wider than
    /// it was: then each of them stands for some minutes in which it was on at
    /// least once.
    pub is_rough: bool,
}

/// An hour, a day or a month.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub from: i64,
    pub to: i64,
    /// What a number did, if it was known.
    pub number: Option<Statistics>,
    /// By how much a meter has grown. `None` for what is no meter.
    pub growth: Option<f64>,
    /// How long something was on, if that was known at any time.
    pub on: Option<On>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct On {
    /// How often it was switched on.
    pub times: u32,
    /// For how many milliseconds it was on.
    pub lasted: i64,
    /// For how many it was known whether it was.
    pub known: i64,
}

/// A time in which something was on, or off. Where nothing is known there is
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub from: i64,
    pub to: i64,
    pub is_on: bool,
}

impl Span {
    /// Of what it is made, and of how many of them.
    const fn parts(self) -> (Period, usize) {
        match self {
            Self::Hours => (Period::Hour, 6),
            Self::Day => (Period::Hour, 24),
            Self::Week => (Period::Day, 7),
            Self::Month => (Period::Day, 30),
            Self::Year => (Period::Month, 12),
        }
    }
}

impl History {
    /// What the entity `id`, or its `attribute`, did in the time `span` up to
    /// `now`. `None` if there is no history of it.
    ///
    /// The hour, day or month of `now` is the last one of the time: a week is
    /// today and the six days before.
    #[must_use]
    pub fn recent(
        &self,
        id: &str,
        attribute: Option<&str>,
        span: Span,
        now: i64,
        is_on: IsOn<'_>,
    ) -> Option<Recent> {
        if split(id).1.is_some() {
            return None;
        }
        let id = attribute.map_or_else(|| id.to_owned(), |name| part(id, name));
        let known = self.known(&id)?;
        let (period, count) = span.parts();
        let mut parts = self.parts(now, period, count);
        let from = parts.first()?.from;
        let (line, step) = self.line_with_step(&id, from, now, POINTS);
        let mut pieces = Vec::new();
        if line.is_empty() {
            let mut was_on = None;
            for part in &mut parts {
                let some = pieces_of(
                    &self.stretches_since(&id, part.from, part.to.min(now)),
                    is_on,
                );
                part.on = on(&some, was_on);
                let last = some.last().filter(|last| last.to == part.to);
                was_on = last.map(|last| last.is_on);
                if period == Period::Hour {
                    for piece in some {
                        add(&mut pieces, piece);
                    }
                }
            }
        } else {
            let is_meter = matches!(Meter::of(Some(&known)), Meter::Total | Meter::Increasing);
            let zone = &self.settings.zone;
            let statistics = self.statistics(&[&id], from, now, period, zone);
            for one in statistics.into_iter().flat_map(|(_, all)| all) {
                if let Some(part) = parts.iter_mut().find(|part| part.from == one.start) {
                    part.number = Some(one);
                    part.growth = is_meter.then_some(one.growth);
                }
            }
        }
        let is_rough = pieces.len() > PIECES;
        if is_rough {
            pieces = rough(&pieces, (from, now));
        }
        Some(Recent {
            from,
            to: now,
            unit: known.unit.clone(),
            step,
            line,
            parts,
            pieces,
            is_rough,
        })
    }

    /// The last `count` hours, days or months up to `now`.
    fn parts(&self, now: i64, period: Period, count: usize) -> Vec<Part> {
        let mut parts = Vec::with_capacity(count);
        let mut at = now;
        while parts.len() < count {
            let (from, to) = self.settings.zone.around(at, period);
            parts.push(Part {
                from,
                to,
                number: None,
                growth: None,
                on: None,
            });
            at = from - 1;
        }
        parts.reverse();
        parts
    }
}

/// Puts `piece` behind the others, as a part of the last one if it is the same.
fn add(pieces: &mut Vec<Piece>, piece: Piece) {
    let last = pieces.last_mut().filter(|last| last.is_on == piece.is_on);
    match last.filter(|last| last.to == piece.from) {
        Some(last) => last.to = piece.to,
        None => pieces.push(piece),
    }
}

fn pieces_of(stretches: &[Stretch], is_on: IsOn<'_>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for stretch in stretches {
        if let Some(is_on) = is_on(&stretch.state) {
            let (from, to) = (stretch.from, stretch.to);
            add(&mut pieces, Piece { from, to, is_on });
        }
    }
    pieces
}

/// How often and how long it was on in these `pieces`. `was_on` is how it was
/// when they begin, if that is known.
fn on(pieces: &[Piece], was_on: Option<bool>) -> Option<On> {
    let mut sum = On::default();
    for (number, piece) in pieces.iter().enumerate() {
        let lasted = piece.to - piece.from;
        sum.known += lasted;
        if piece.is_on {
            sum.lasted += lasted;
            // What was on already is not switched on.
            let goes_on = number == 0 && was_on == Some(true);
            sum.times += u32::from(!goes_on);
        }
    }
    (!pieces.is_empty()).then_some(sum)
}

/// The same with no more pieces than there is room for. What was on for a
/// moment is still seen.
fn rough(pieces: &[Piece], (from, to): (i64, i64)) -> Vec<Piece> {
    let count = i64::try_from(PIECES).unwrap_or(i64::MAX);
    let width = (to - from - 1) / count + 1;
    let mut rough = Vec::new();
    let mut rest = pieces;
    let mut at = from;
    while at < to {
        let end = (at + width).min(to);
        let begun = rest.partition_point(|piece| piece.from < end);
        if begun > 0 {
            let is_on = rest[..begun].iter().any(|piece| piece.is_on);
            add(
                &mut rough,
                Piece {
                    from: at,
                    to: end,
                    is_on,
                },
            );
        }
        let over = rest.partition_point(|piece| piece.to <= end);
        rest = &rest[over..];
        at = end;
    }
    rough
}

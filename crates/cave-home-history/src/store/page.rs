// SPDX-License-Identifier: Apache-2.0
//! What a page shows of one entity, in one answer that is never large.
//!
//! As JSON it is
//!
//! ```json
//! {
//!   "entity_id": "climate.bath",
//!   "name": "Bath",
//!   "from": 1766066400000,
//!   "to": 1766088000000,
//!   "series": [
//!     {
//!       "attribute": "current_temperature",
//!       "unit": "°C",
//!       "step": 0,
//!       "line": [[1766066400000, 19.5, 19.5, 19.5], [1766070000000]],
//!       "amounts": [],
//!       "stretches": [],
//!       "is_cut": false
//!     }
//!   ],
//!   "last_change": { "at": 1766084400000, "state": "off" },
//!   "last_active": null
//! }
//! ```
//!
//! with times in milliseconds since 1970 in UTC, as a browser has them.

use super::history::History;
use super::query::{Known, Point};
use super::segment::{DAY, HOUR};
use super::value::{LAST_RESET, Value, part, split};
use super::window::Meter;
use super::zone::Period;
use serde::ser::SerializeSeq;
use serde::{Serialize, Serializer};
use std::str::FromStr;
use std::sync::Arc;

/// The most points of a line: more than a phone has room for is of no use.
pub(super) const POINTS: usize = 300;
/// The most stretches of a series.
const STRETCHES: usize = 200;
/// The states of a thing that somebody asks for: when was it last open?
const ACTIVE: [&str; 3] = ["on", "open", "unlocked"];

/// How long the time is that a page shows. It ends now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Span {
    /// Six of them.
    Hours,
    Day,
    Week,
    /// 30 days.
    Month,
    /// 365 days.
    Year,
}

impl Span {
    const fn length(self) -> i64 {
        match self {
            Self::Hours => 6 * HOUR,
            Self::Day => DAY,
            Self::Week => 7 * DAY,
            Self::Month => 30 * DAY,
            Self::Year => 365 * DAY,
        }
    }

    /// For which times the amounts of a meter are.
    const fn period(self) -> Period {
        match self {
            Self::Hours | Self::Day => Period::Hour,
            Self::Week | Self::Month => Period::Day,
            Self::Year => Period::Month,
        }
    }
}

/// The text is none of `hours`, `day`, `week`, `month` and `year`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a time is `hours`, `day`, `week`, `month` or `year`")]
pub struct NoSpan;

impl FromStr for Span {
    type Err = NoSpan;

    fn from_str(text: &str) -> Result<Self, NoSpan> {
        Ok(match text {
            "hours" => Self::Hours,
            "day" => Self::Day,
            "week" => Self::Week,
            "month" => Self::Month,
            "year" => Self::Year,
            _ => return Err(NoSpan),
        })
    }
}

/// All that a page shows of one entity.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Page {
    pub entity_id: Arc<str>,
    /// What it is called now.
    pub name: Option<Arc<str>>,
    pub from: i64,
    pub to: i64,
    /// The entity itself, and then its attributes in the order of their names.
    pub series: Vec<Series>,
    /// When it last became something else, and what.
    pub last_change: Option<Moment>,
    /// When it was last switched on, opened or unlocked.
    pub last_active: Option<i64>,
}

/// The entity, or one of its attributes. It has a line if it is a number, and
/// stretches if not.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Series {
    /// `None` for the entity itself.
    pub attribute: Option<Arc<str>>,
    pub unit: Option<Arc<str>>,
    /// For how many milliseconds each point of the line stands. With 0 the
    /// points are the states themselves, and each is what it was until the
    /// next one.
    pub step: i64,
    /// As lists: the time, the average, the smallest and the largest; or the
    /// time alone, where a gap begins.
    #[serde(serialize_with = "points")]
    pub line: Vec<Point>,
    /// By how much a meter has grown in each hour, day or month. The first of
    /// them may begin before the page.
    pub amounts: Vec<Amount>,
    pub stretches: Vec<Stretch>,
    /// Whether there were more stretches than a page has room for: then these
    /// are the latest.
    pub is_cut: bool,
}

/// How much a meter has grown in a time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Amount {
    pub from: i64,
    pub to: i64,
    pub growth: f64,
}

/// What something was in a time. Where nothing is known there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stretch {
    pub from: i64,
    pub to: i64,
    pub state: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Moment {
    pub at: i64,
    pub state: String,
}

impl Page {
    /// It as the text for a browser.
    #[must_use]
    pub fn to_json(&self) -> String {
        // There is nothing in it that has no form in JSON.
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// A number as short as anybody can see it.
fn short(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn points<S: Serializer>(line: &[Point], serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    #[serde(untagged)]
    enum Entry {
        Known(i64, f64, f64, f64),
        Gap([i64; 1]),
    }
    let mut list = serializer.serialize_seq(Some(line.len()))?;
    for point in line {
        list.serialize_element(&match point.value {
            Some(Known {
                mean,
                smallest,
                largest,
            }) => Entry::Known(point.at, short(mean), short(smallest), short(largest)),
            None => Entry::Gap([point.at]),
        })?;
    }
    list.end()
}

impl History {
    /// What a page shows of the entity `id` in the time `span` up to `now`.
    /// `None` if there is no history of it.
    ///
    /// However much has happened, each line has 300 points at most and each
    /// series the 200 latest stretches.
    #[must_use]
    pub fn page(&self, id: &str, span: Span, now: i64) -> Option<Page> {
        if split(id).1.is_some() {
            return None;
        }
        let known = self.known(id)?;
        let from = now - span.length();
        let mut series = vec![self.series(id, None, span, (from, now))];
        for name in self.attributes(id) {
            if &*name != LAST_RESET {
                let part = part(id, &name);
                series.push(self.series(&part, Some(name), span, (from, now)));
            }
        }
        let is_number = series[0].stretches.is_empty() && !series[0].line.is_empty();
        let last = |to: Option<&str>| {
            let last = (!is_number).then(|| self.last_change(id, to, now.saturating_add(1)));
            last.flatten()
        };
        Some(Page {
            entity_id: id.into(),
            name: known.name.clone(),
            from,
            to: now,
            last_change: last(None).map(|change| Moment {
                at: change.at,
                state: change.value.to_string(),
            }),
            last_active: ACTIVE
                .iter()
                .filter_map(|state| last(Some(state)))
                .map(|change| change.at)
                .max(),
            series,
        })
    }

    fn series(
        &self,
        id: &str,
        attribute: Option<Arc<str>>,
        span: Span,
        (from, to): (i64, i64),
    ) -> Series {
        let known = self.known(id);
        let (line, step) = self.line_with_step(id, from, to, POINTS);
        let (stretches, is_cut) = if line.is_empty() {
            self.stretches(id, from, to)
        } else {
            (Vec::new(), false)
        };
        let is_meter = matches!(
            Meter::of(known.as_deref()),
            Meter::Total | Meter::Increasing
        );
        Series {
            attribute,
            unit: known.and_then(|known| known.unit.clone()),
            step,
            line,
            amounts: if is_meter {
                self.amounts(id, from, to, span.period())
            } else {
                Vec::new()
            },
            stretches,
            is_cut,
        }
    }

    fn amounts(&self, id: &str, from: i64, to: i64, period: Period) -> Vec<Amount> {
        let zone = &self.settings.zone;
        // The first one from its beginning, or it would be too small.
        let from = zone.around(from, period).0;
        let statistics = self.statistics(&[id], from, to, period, zone);
        let all = statistics.into_iter().flat_map(|(_, all)| all);
        all.map(|one| Amount {
            from: one.start,
            to: one.end,
            growth: short(one.growth),
        })
        .collect()
    }

    /// The latest stretches between two times, and whether there were more.
    fn stretches(&self, id: &str, from: i64, to: i64) -> (Vec<Stretch>, bool) {
        // Backwards, and no further than there is room.
        let mut length = HOUR;
        loop {
            let start = to.saturating_sub(length).max(from);
            let mut stretches = self.stretches_since(id, start, to);
            let is_enough = stretches.len() > STRETCHES;
            if is_enough || start == from {
                stretches.drain(..stretches.len().saturating_sub(STRETCHES));
                return (stretches, is_enough);
            }
            length = length.saturating_mul(4);
        }
    }

    pub(super) fn stretches_since(&self, id: &str, from: i64, to: i64) -> Vec<Stretch> {
        let to = to.min(self.known_until());
        if from >= to {
            return Vec::new();
        }
        let Some(states) = self.states(&[id], from, to).pop() else {
            return Vec::new();
        };
        let before = states.before.map(|before| (from, before.value));
        let changes = states.changes.into_iter();
        let all: Vec<_> = before
            .into_iter()
            .chain(changes.map(|change| (change.at, change.value)))
            .collect();
        let ends = all.iter().skip(1).map(|(at, _)| *at).chain([to]);
        let mut stretches: Vec<Stretch> = Vec::new();
        for ((from, value), to) in all.iter().zip(ends) {
            let Value::Word(state) = value else { continue };
            match stretches.last_mut() {
                Some(last) if last.state == *state && last.to == *from => last.to = to,
                _ => stretches.push(Stretch {
                    from: *from,
                    to,
                    state: state.clone(),
                }),
            }
        }
        stretches
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The questions: what was, when, and how much on average.

use super::history::{History, day_of};
use super::hot::HotEntity;
use super::segment::{DAY, FIVE_MINUTES, HOUR, Kind, Listed, Segment};
use super::tidy::{add_up, closing, id_now, in_order};
use super::value::{Description, EVENT_TYPE, Entry, LAST_RESET, Number, OF, Value, part, split};
use super::window::{Meter, Rule, Standing, Sum, Window, resets, windows_of};
use super::zone::{Period, Zone};
use crate::aggregate::bucket_start;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

/// What an entity was between two times.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityStates {
    pub entity_id: Arc<str>,
    /// The state when the time began, and since when it was. `None` if that is
    /// not known.
    pub before: Option<Entry>,
    /// The changes since, in their order.
    pub changes: Vec<Entry>,
}

/// What an entity was at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct StateAt {
    pub value: Value,
    /// Since when it was that, or when the time began of which it is the
    /// average.
    pub since: i64,
    /// Whether only the average of the five minutes or of the hour is known.
    pub is_average: bool,
}

/// A point of a line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub at: i64,
    /// What it was from then until the next point; `None` if that is not
    /// known, and the line has a gap.
    pub value: Option<Known>,
}

/// A number, or what is known of many.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Known {
    pub mean: f64,
    pub smallest: f64,
    pub largest: f64,
}

/// What a number did in an hour, a day, a week or a month.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Statistics {
    pub start: i64,
    pub end: i64,
    /// The average over the time the number was known. A value counts for as
    /// long as it was the value.
    pub mean: f64,
    pub smallest: f64,
    pub largest: f64,
    /// By how much a meter has grown: the energy of a day. 0 for what is no
    /// meter.
    pub growth: f64,
    /// How often the device said another number.
    pub changes: u32,
    /// For how many milliseconds the number was known.
    pub known_for: i64,
}

/// Something that happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub at: i64,
    pub entity_id: Arc<str>,
    /// What the entity was called then.
    pub name: Option<Arc<str>>,
    /// What it was from then on: `on`, `open`.
    pub state: Arc<str>,
    /// What happened, if the entity is an `event`, a press of a button say: the
    /// state of those is only when it was.
    pub kind: Option<Arc<str>>,
}

/// An entity of which there is a history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    pub entity_id: Arc<str>,
    /// What is known about it now.
    pub description: Arc<Description>,
}

/// All that there is about one entity at one moment.
pub struct One {
    id: Arc<str>,
    segments: Vec<Arc<Segment>>,
    /// What is in memory, the older part first.
    hot: Vec<HotEntity>,
    holes: Vec<(i64, i64)>,
    known_until: i64,
    /// What it has said about when it began again, if it is a meter that does.
    last_reset: Option<Box<Self>>,
}

/// How the averages of a day are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// From the averages there are.
    Averages,
    /// From the states.
    States,
    /// From the averages and from states that are not in them.
    Both,
    /// From some of the states: a file of the day cannot be read.
    Rest,
}

impl History {
    pub(super) fn one(&self, id: &str) -> One {
        let reset = part(id, LAST_RESET);
        let has_reset = self.view.read().entities.contains_key(&*reset);
        let last_reset = has_reset.then(|| Box::new(self.one(&reset)));
        let view = self.view.read();
        let parts = view.frozen.iter().map(|frozen| &**frozen);
        let hot = parts.chain([&view.hot]);
        One {
            id: id.into(),
            segments: view.segments_of(id),
            hot: hot
                .filter_map(|hot| hot.entities.get(id).cloned())
                .collect(),
            holes: view.holes.clone(),
            known_until: self.known_until(),
            last_reset,
        }
    }

    /// The attributes of the entity `id` of which there is a history, in the
    /// order of their names. What is asked with their [ids](part) is
    /// answered like that of an entity.
    #[must_use]
    pub fn attributes(&self, id: &str) -> Vec<Arc<str>> {
        let first = format!("{id}{OF}");
        let name = |known: &Arc<str>| known.strip_prefix(&*first).map(Arc::from);
        self.view.read().entities.keys().filter_map(name).collect()
    }

    /// The entities of which there is a history, in the order of their ids.
    #[must_use]
    pub fn entities(&self) -> Vec<Entity> {
        let mut known = self.view.read().entities.clone();
        known.retain(|id, _| !id.contains(OF));
        let entity = |(entity_id, (_, description))| Entity {
            entity_id,
            description,
        };
        known.into_iter().map(entity).collect()
    }

    /// The entities that have ever been `state`, of those for which `is_asked`
    /// says yes.
    ///
    /// Only the files are read that have the word anywhere.
    #[must_use]
    pub fn have_been(&self, state: &str, is_asked: impl Fn(&str) -> bool) -> BTreeSet<Arc<str>> {
        let is_it = |value: &Value| matches!(value, Value::Word(word) if &**word == state);
        let view = self.view.read();
        let segments = view.segments.clone();
        let moves = view.moves.clone();
        let mut found = BTreeSet::new();
        for hot in view
            .frozen
            .iter()
            .map(|frozen| &**frozen)
            .chain([&view.hot])
        {
            for (id, entity) in &hot.entities {
                let mut states = entity.states(i64::MIN, i64::MAX).into_iter();
                if is_asked(split(id).0) && states.any(|entry| is_it(&entry.value)) {
                    found.insert(split(id).0.into());
                }
            }
        }
        drop(view);
        for segment in segments.iter().filter(|segment| segment.has_word(state)) {
            for listed in segment.entities() {
                let id = id_now(&moves, segment.about.number, &listed.id);
                let Some(id) = id.filter(|id| is_asked(split(id).0)) else {
                    continue;
                };
                let id = split(&id).0;
                let stood = [&listed.opening, &listed.closing].into_iter().flatten();
                let was = || segment.states(listed, i64::MIN, i64::MAX);
                if !found.contains(id)
                    && (stood.into_iter().any(|standing| is_it(&standing.value))
                        || was().iter().any(|entry| is_it(&entry.value)))
                {
                    found.insert(id.into());
                }
            }
        }
        found
    }

    /// The states of the entities `ids` from the time `from` on and before
    /// `to`.
    ///
    /// Of the days of which there are only averages, these are the states
    /// that are no numbers, and the first number after each of those.
    #[must_use]
    pub fn states(&self, ids: &[&str], from: i64, to: i64) -> Vec<EntityStates> {
        let states = |id: &&str| {
            let one = self.one(id);
            let before = one.standing(from.saturating_sub(1));
            let before = before.filter(|(standing, _)| standing.value != Value::Nothing);
            EntityStates {
                before: before.map(|(standing, _)| Entry {
                    at: standing.since,
                    value: standing.value,
                }),
                changes: one.states(from, to),
                entity_id: one.id,
            }
        };
        ids.iter().map(states).collect()
    }

    /// What the entity `id` was at the time `at`, `None` if that is not known.
    #[must_use]
    pub fn state_at(&self, id: &str, at: i64) -> Option<StateAt> {
        let one = self.one(id);
        let (standing, is_exact) = one.standing(at)?;
        if standing.value == Value::Nothing {
            return None;
        }
        if is_exact {
            return Some(StateAt {
                value: standing.value,
                since: standing.since,
                is_average: false,
            });
        }
        let (windows, width) = one.windows(at - HOUR + 1, at + 1);
        let is_around = |w: &&Window| (w.start..w.start + width).contains(&at);
        windows.iter().rev().find(is_around).map(|window| StateAt {
            value: Value::Number(window.mean),
            since: window.start,
            is_average: true,
        })
    }

    /// When the entity `id` last changed before the time `before`, and to
    /// what; with `to`, when it last changed to that: when the door was last
    /// opened.
    ///
    /// That the hub was off, or that the device could not be reached, is no
    /// change, if the state was the same afterwards. The first state that is
    /// known is none either: nobody knows since when it was. A number is
    /// found only in the days of which there are details.
    #[must_use]
    pub fn last_change(&self, id: &str, to: Option<&str>, before: i64) -> Option<Entry> {
        let one = self.one(id);
        let first = one.first_time()?;
        let mut span = DAY;
        loop {
            let from = before.saturating_sub(span).max(first);
            let changes = one.happenings(from, before);
            let is_it = |change: &Entry| to.is_none_or(|to| change.value.to_string() == to);
            if let Some(change) = changes.into_iter().rev().find(is_it) {
                return Some(change);
            }
            if from <= first {
                return None;
            }
            span = span.saturating_mul(4);
        }
    }

    /// The number of the entity `id` from the time `from` to `to` as a line
    /// with at most `most` points, the times of which are in their order.
    ///
    /// When there are more states, a point stands for all of them until the
    /// next point: with their average, and the smallest and the largest, so
    /// that a short peak can be seen.
    #[must_use]
    pub fn line(&self, id: &str, from: i64, to: i64, most: usize) -> Vec<Point> {
        self.line_with_step(id, from, to, most).0
    }

    /// The line, and for how long each point stands; 0 if the points are the
    /// states themselves.
    pub(super) fn line_with_step(
        &self,
        id: &str,
        from: i64,
        to: i64,
        most: usize,
    ) -> (Vec<Point>, i64) {
        let one = self.one(id);
        let to = to.min(one.known_until);
        let parts = i64::try_from(most).unwrap_or(i64::MAX);
        if from >= to || parts == 0 {
            return (Vec::new(), 0);
        }
        // One part more than it has points begins before `from`.
        let width = (to - from - 1) / (parts - 1).max(1) + 1;
        let (windows, width) = if one.has_details(from, to) {
            let before = one.standing(from - 1).map(|(standing, _)| standing);
            let states = one.states(from, to);
            if states.len() < most {
                return (exact_line(before.as_ref(), &states, from), 0);
            }
            let rule = Rule::from(one.meter(to));
            let windows = windows_of(before.as_ref(), &states, (from, to), width, &rule);
            (windows, width)
        } else {
            let (windows, narrowest) = one.windows(from, to);
            // Whole windows only.
            (
                windows,
                (width - 1).div_euclid(narrowest) * narrowest + narrowest,
            )
        };
        if parts == 1 {
            let mut sum = Sum::new(one.meter(to));
            for window in &windows {
                sum.add(window);
            }
            let point = known(&sum).map(|value| Point {
                at: from,
                value: Some(value),
            });
            return (point.into_iter().collect(), to - from);
        }
        (line_of(&windows, width, (from, to), one.meter(to)), width)
    }

    /// What the numbers of the entities `ids` did from the time `from` to
    /// `to`, for each hour, day, week or month in the time zone `zone`.
    ///
    /// Of old days only the average of each hour is known. There, an hour
    /// counts to the day in which it begins.
    #[must_use]
    pub fn statistics(
        &self,
        ids: &[&str],
        from: i64,
        to: i64,
        period: Period,
        zone: &Zone,
    ) -> Vec<(Arc<str>, Vec<Statistics>)> {
        let statistics = |id: &&str| {
            let one = self.one(id);
            let meter = one.meter(to);
            let mut all: Vec<((i64, i64), Sum)> = Vec::new();
            for window in one.windows(from, to).0 {
                let is_in =
                    |((start, end), _): &((i64, i64), Sum)| (*start..*end).contains(&window.start);
                if !all.last().is_some_and(is_in) {
                    let around = zone.around(window.start, period);
                    all.push((around, Sum::new(meter)));
                }
                if let Some((_, sum)) = all.last_mut() {
                    sum.add(&window);
                }
            }
            let all = all.into_iter().filter_map(|((start, end), sum)| {
                Some(Statistics {
                    start,
                    end,
                    mean: sum.mean()?,
                    smallest: sum.smallest,
                    largest: sum.largest,
                    growth: sum.growth(),
                    changes: sum.changes,
                    known_for: sum.covered,
                })
            });
            let all = all.collect();
            (one.id, all)
        };
        ids.iter().map(statistics).collect()
    }

    /// What happened from the time `from` on and before `to` to the entities
    /// `ids`, or to all with none, in the order of the times: the first
    /// `most`, and those of the same millisecond as the last one. Ask again
    /// from the time after the last one for more.
    ///
    /// The changes of a number are not among them, nor that a device could
    /// not be reached or that the hub was off.
    #[must_use]
    pub fn events(&self, ids: &[&str], from: i64, to: i64, most: usize) -> Vec<Event> {
        let all: Vec<One> = if ids.is_empty() {
            let entities = self.entities();
            entities.iter().map(|e| self.one(&e.entity_id)).collect()
        } else {
            ids.iter().map(|id| self.one(id)).collect()
        };
        let first = all.iter().filter_map(One::first_time).min();
        let to = to.min(self.known_until().saturating_add(1));
        let (mut start, mut span) = (from.max(first.unwrap_or(to)), DAY);
        let mut events: Vec<Event> = Vec::new();
        while start < to && events.len() < most {
            let end = start.saturating_add(span).min(to);
            for one in &all {
                let mut names = None;
                let kinds = if one.is_event() {
                    self.one(&part(&one.id, EVENT_TYPE)).kinds(start, end)
                } else {
                    Kinds::default()
                };
                for change in one.happenings(start, end) {
                    if let Value::Word(state) = change.value {
                        let names = names.get_or_insert_with(|| one.descriptions());
                        events.push(Event {
                            at: change.at,
                            entity_id: one.id.clone(),
                            name: at_time(names, change.at).and_then(|d| d.name.clone()),
                            state,
                            kind: kinds.at(change.at),
                        });
                    }
                }
            }
            (start, span) = (end, span.saturating_mul(2));
        }
        events.sort_by_key(|event| event.at);
        if let Some(last) = most.checked_sub(1).and_then(|last| events.get(last)) {
            let last = last.at;
            events.retain(|event| event.at <= last);
        } else if most == 0 {
            events.clear();
        }
        events
    }

    /// What is known about the entity or attribute `id` now.
    pub(super) fn known(&self, id: &str) -> Option<Arc<Description>> {
        let view = self.view.read();
        view.entities.get(id).map(|(_, known)| known.clone())
    }

    /// What was known about the entity `id` at the time `at`: what it was
    /// called then.
    #[must_use]
    pub fn described(&self, id: &str, at: i64) -> Option<Arc<Description>> {
        at_time(&self.descriptions(id), at).cloned()
    }

    pub(super) fn descriptions(&self, id: &str) -> Vec<(i64, Arc<Description>)> {
        self.one(id).descriptions()
    }
}

/// What of `known` was known at the time `at`. Before the first it is that.
fn at_time(known: &[(i64, Arc<Description>)], at: i64) -> Option<&Arc<Description>> {
    let place = known.partition_point(|(since, _)| *since <= at);
    known.get(place.saturating_sub(1)).map(|(_, known)| known)
}

/// Whether the state says something about the thing itself.
fn tells(value: &Value) -> bool {
    match value {
        Value::Nothing => false,
        Value::Number(_) => true,
        Value::Word(word) => !matches!(&**word, "unavailable" | "unknown"),
    }
}

/// What an event was at each moment of a time.
#[derive(Default)]
struct Kinds {
    before: Option<Value>,
    then: Vec<Entry>,
}

impl Kinds {
    fn at(&self, at: i64) -> Option<Arc<str>> {
        let later = self.then.partition_point(|entry| entry.at <= at);
        let last = later.checked_sub(1).map(|last| &self.then[last].value);
        match last.or(self.before.as_ref())? {
            Value::Word(word) => Some(word.clone()),
            _ => None,
        }
    }
}

impl One {
    /// The files that have states of the entity.
    fn with_states(&self) -> impl Iterator<Item = (&Arc<Segment>, &Listed)> {
        let segments = self.segments.iter();
        let segments = segments.filter(|s| s.about.kind != Kind::FiveMinutes);
        segments.filter_map(|s| Some((s, s.entity(&self.id)?)))
    }

    fn is_event(&self) -> bool {
        self.id.starts_with("event.")
    }

    /// What it was when `start` came, and from then on until `end`.
    fn kinds(&self, start: i64, end: i64) -> Kinds {
        let before = self.standing(start.saturating_sub(1));
        Kinds {
            before: before.map(|(standing, _)| standing.value),
            then: self.states(start, end),
        }
    }

    /// The time of the first state.
    fn first_time(&self) -> Option<i64> {
        let spans = self.with_states().filter_map(|(_, listed)| {
            let opening = listed.opening.as_ref().map(|opening| opening.since);
            opening.or_else(|| listed.span().map(|(first, _)| first))
        });
        let hot = self.hot.iter();
        let hot = hot.filter_map(|hot| Some(hot.states(i64::MIN, i64::MAX).first()?.at));
        spans.chain(hot).min()
    }

    fn descriptions(&self) -> Vec<(i64, Arc<Description>)> {
        let segments = self.segments.iter().filter_map(|s| s.entity(&self.id));
        let mut known: Vec<_> = segments
            .flat_map(|listed| listed.descriptions.iter().cloned())
            .chain(self.hot.iter().flat_map(HotEntity::descriptions))
            .collect();
        known.sort_by_key(|(at, _)| *at);
        known.dedup_by(|b, a| a.1 == b.1);
        known
    }

    /// How its number was counted at the time `at`.
    fn meter(&self, at: i64) -> Meter {
        Meter::of(at_time(&self.descriptions(), at).map(|known| &**known))
    }

    /// When the meter began again before `to`, as the numbers from `from` on
    /// see it: what was said after the last number before that counts as said
    /// at `from`.
    pub(super) fn resets(&self, meter: Meter, from: i64, to: i64) -> Vec<i64> {
        let (Some(one), Meter::Total) = (&self.last_reset, meter) else {
            return Vec::new();
        };
        let first = self.last_number(from).map_or(from, |at| at + 1);
        let before = one.standing(first - 1).map(|(standing, _)| standing.value);
        let mut resets = resets(before.as_ref(), &one.states(first, to));
        for at in &mut resets {
            *at = (*at).max(from);
        }
        resets
    }

    /// When the last number before `before` was said, if that is known.
    fn last_number(&self, mut before: i64) -> Option<i64> {
        loop {
            let (standing, is_exact) = self.standing(before - 1)?;
            if standing.value.number().is_some() {
                return is_exact.then_some(standing.since);
            }
            // There is one, further back.
            standing.number?;
            let day = day_of(standing.since) * DAY;
            if !self.has_details(day, standing.since + 1) {
                return None;
            }
            let earlier = self.states(day, standing.since);
            let last = earlier.iter().rfind(|state| state.value.number().is_some());
            if let Some(last) = last {
                return Some(last.at);
            }
            before = day;
        }
    }

    /// The last state before `before` that says something about the thing
    /// itself, if there is one.
    fn last_told(&self, mut before: i64) -> Option<Value> {
        loop {
            let Some((standing, _)) = self.standing(before.saturating_sub(1)) else {
                before = self.earlier(before)?;
                continue;
            };
            if tells(&standing.value) {
                return Some(standing.value);
            }
            // A whole day at once: it may have been away very often.
            let day = day_of(standing.since) * DAY;
            let earlier = self.states(day, standing.since);
            if let Some(last) = earlier.into_iter().rfind(|state| tells(&state.value)) {
                return Some(last.value);
            }
            before = day;
        }
    }

    /// The end of the last day before `before` of which there is a file with the
    /// entity: nothing is known of it on the days after that one. `None` if there
    /// is none, or if a file from in between is missing.
    fn earlier(&self, before: i64) -> Option<i64> {
        let day = day_of(before.saturating_sub(1));
        let days = self.with_states().map(|(s, _)| s.about.last_day());
        let last = days.filter(|last| *last < day).max()?;
        let is_missing = |(first, end): &(i64, i64)| *end > last && *first <= day;
        (!self.holes.iter().any(is_missing)).then_some((last + 1) * DAY)
    }

    /// The states from `from` on and before `to`.
    fn states(&self, from: i64, to: i64) -> Vec<Entry> {
        let mut states = Vec::new();
        for (segment, listed) in self.with_states() {
            let number = segment.about.number;
            let part = segment.states(listed, from, to).into_iter();
            states.extend(part.map(|state| (number, state)));
        }
        for hot in &self.hot {
            // Sorting keeps the order of what is the same: the later part of
            // the memory counts.
            let part = hot.states(from, to).into_iter();
            states.extend(part.map(|state| (u64::MAX, state)));
        }
        in_order(states)
    }

    /// The state at the time `at`, and whether that is exact: of an old day
    /// only averages are known of a number.
    fn standing(&self, at: i64) -> Option<(Standing, bool)> {
        let day = day_of(at);
        let end = at.saturating_add(1);
        let mut states: Vec<(u64, Entry)> = Vec::new();
        for hot in &self.hot {
            states.extend(hot.states(i64::MIN, end).into_iter().map(|s| (u64::MAX, s)));
        }
        // The files backwards from that day to one that says what was the
        // state at its end.
        let mut segments: Vec<&Arc<Segment>> = self.segments.iter().collect();
        segments.retain(|s| s.about.kind != Kind::FiveMinutes && s.about.first_day <= day);
        segments.sort_by_key(|s| {
            let is_detail = s.about.kind == Kind::Detail;
            (
                s.about.last_day(),
                !s.about.is_sealed,
                is_detail,
                s.about.number,
            )
        });
        let (mut opening, mut is_exact) = (None, true);
        // The day up to which everything is known.
        let mut known_day = i64::MIN;
        while let Some(segment) = segments.pop() {
            let listed = segment.entity(&self.id);
            if !segment.about.is_sealed {
                let part = listed.map(|listed| segment.states(listed, i64::MIN, end));
                let part = part.into_iter().flatten();
                states.extend(part.map(|state| (segment.about.number, state)));
                continue;
            }
            known_day = segment.about.last_day();
            // What was the state at its end is known also of an old number.
            if (known_day + 1) * DAY <= end {
                opening = listed.and_then(|listed| listed.closing.clone());
                break;
            }
            let within = listed.map(|listed| segment.states(listed, i64::MIN, end));
            let within = within.unwrap_or_default();
            is_exact = segment.about.kind == Kind::Detail;
            opening = listed.and_then(|listed| listed.opening.clone());
            opening = closing(opening.as_ref(), &within);
            break;
        }
        let states = in_order(states);
        // Something that came late may be older than that.
        let is_later = |state: &Entry| {
            let is_new = |o: &Standing| o.value == Value::Nothing && state.value != Value::Nothing;
            let is_later = |o: &Standing| state.at > o.since || (state.at == o.since && is_new(o));
            opening.as_ref().is_none_or(is_later)
        };
        let later: Vec<Entry> = states.into_iter().filter(is_later).collect();
        if let Some(last) = later.last() {
            (is_exact, known_day) = (true, known_day.max(day_of(last.at)));
        }
        let is_missing = |(first, last): &(i64, i64)| *last > known_day && *first <= day;
        if self.holes.iter().any(is_missing) {
            return None;
        }
        let standing = closing(opening.as_ref(), &later)?;
        let is_exact = is_exact || standing.value.number().is_none();
        Some((standing, is_exact))
    }

    /// The changes to another state from `from` on and before `to`, where
    /// what says nothing about the thing itself does not count.
    fn happenings(&self, from: i64, to: i64) -> Vec<Entry> {
        let mut last = self.last_told(from);
        let mut changes = Vec::new();
        for state in self.states(from, to) {
            if tells(&state.value) && last.as_ref() != Some(&state.value) {
                let before = last.replace(state.value.clone());
                // Nobody knows since when the first one was, except for an
                // event, of which that is the state.
                if before.is_some() || self.is_event() {
                    changes.push(state);
                }
            }
        }
        changes
    }

    /// Whether every state from `from` to `to` is there.
    fn has_details(&self, from: i64, to: i64) -> bool {
        let days = day_of(from)..day_of(to - 1) + 1;
        let details = self.days_of(Kind::Detail, &days);
        let averages = self.days_of(Kind::Hours, &days);
        averages.is_subset(&details)
    }

    /// The days within `days` of which there are files of `kind`.
    fn days_of(&self, kind: Kind, days: &Range<i64>) -> BTreeSet<i64> {
        let segments = self.segments.iter().filter(|s| s.about.kind == kind);
        let all = segments.flat_map(|s| s.about.present_days());
        all.filter(|day| days.contains(day)).collect()
    }

    /// The averages of the times from `from` on and before `to`, and how
    /// long the longest of these times is.
    fn windows(&self, from: i64, to: i64) -> (Vec<Window>, i64) {
        let to = to.min(self.known_until);
        if from >= to {
            return (Vec::new(), FIVE_MINUTES);
        }
        let days = day_of(from)..day_of(to - 1) + 1;
        let five_minutes = self.days_of(Kind::FiveMinutes, &days);
        let hours = self.days_of(Kind::Hours, &days);
        let late = self.late_days(&days);
        let sources = self.sources();
        let way = |day: &i64| {
            let is_averaged = five_minutes.contains(day) || hours.contains(day);
            let is_hole = self.holes.iter().any(|(a, b)| (a..=b).contains(&day));
            match (is_averaged, late.contains(day)) {
                (true, false) => Way::Averages,
                (true, true) if sources.contains(day) => Way::States,
                (true, true) => Way::Both,
                (false, _) if is_hole => Way::Rest,
                (false, _) => Way::States,
            }
        };
        let mut windows = Vec::new();
        let mut averaged = BTreeSet::new();
        let mut day = days.start;
        while day < days.end {
            let first = day;
            let how = way(&day);
            day += 1;
            while how != Way::Rest && day < days.end && way(&day) == how {
                day += 1;
            }
            if matches!(how, Way::Averages | Way::Both) {
                averaged.extend(first..day);
            }
            if how == Way::Averages {
                continue;
            }
            let time = ((first * DAY).max(from), (day * DAY).min(to));
            let before = (how == Way::States).then(|| self.standing(time.0 - 1));
            let before = before.flatten().filter(|(_, is_exact)| *is_exact);
            let before = before.map(|(standing, _)| standing);
            let states = match how {
                Way::Both => self.late_states(time.0, time.1),
                _ => self.states(time.0, time.1),
            };
            let meter = self.meter(time.1);
            let rule = Rule {
                resets: self.resets(meter, time.0, time.1),
                ..Rule::from(meter)
            };
            windows.extend(windows_of(
                before.as_ref(),
                &states,
                time,
                FIVE_MINUTES,
                &rule,
            ));
        }
        let mut width = FIVE_MINUTES;
        for segment in &self.segments {
            let kind = segment.about.kind;
            let listed = segment.entity(&self.id);
            let (Some(listed), true) = (listed, kind != Kind::Detail) else {
                continue;
            };
            for window in segment.windows(listed, from, to) {
                let day = day_of(window.start);
                let is_finest = kind == Kind::FiveMinutes || !five_minutes.contains(&day);
                if is_finest && averaged.contains(&day) {
                    width = width.max(kind.width());
                    windows.push(window);
                }
            }
        }
        (add_up(windows, self.meter(to)), width)
    }

    /// The days with states that are in no file of a day that is over.
    fn late_days(&self, days: &Range<i64>) -> BTreeSet<i64> {
        let late = self.late_states(days.start * DAY, days.end * DAY);
        late.iter().map(|state| day_of(state.at)).collect()
    }

    fn late_states(&self, from: i64, to: i64) -> Vec<Entry> {
        let mut states = Vec::new();
        for (segment, listed) in self.with_states() {
            if !segment.about.is_sealed {
                let part = segment.states(listed, from, to).into_iter();
                states.extend(part.map(|state| (segment.about.number, state)));
            }
        }
        for hot in &self.hot {
            states.extend(hot.states(from, to).into_iter().map(|s| (u64::MAX, s)));
        }
        in_order(states)
    }

    /// The days of which there are the details the averages are from.
    fn sources(&self) -> BTreeSet<i64> {
        let segments = self.segments.iter();
        let sealed = segments.filter(|s| s.about.kind == Kind::Detail && s.about.is_sealed);
        sealed.map(|s| s.about.first_day).collect()
    }
}

fn known(sum: &Sum) -> Option<Known> {
    Some(Known {
        mean: sum.mean()?,
        smallest: sum.smallest,
        largest: sum.largest,
    })
}

/// The states themselves as a line.
fn exact_line(before: Option<&Standing>, states: &[Entry], from: i64) -> Vec<Point> {
    let point = |at: i64, number: Option<Number>| Point {
        at,
        value: number.map(Number::value).map(|value| Known {
            mean: value,
            smallest: value,
            largest: value,
        }),
    };
    let first = before.and_then(|before| before.value.number());
    let first = first.map(|number| point(from, Some(number)));
    let states = states.iter().map(|s| point(s.at, s.value.number()));
    let mut line: Vec<Point> = first.into_iter().chain(states).collect();
    // One gap is one point.
    line.dedup_by(|b, a| a.value.is_none() && b.value.is_none());
    if line.first().is_some_and(|first| first.value.is_none()) {
        line.remove(0);
    }
    line
}

/// The line of `windows` with a point for each `width` milliseconds.
fn line_of(windows: &[Window], width: i64, (from, to): (i64, i64), meter: Meter) -> Vec<Point> {
    let mut parts: Vec<(i64, Sum)> = Vec::new();
    for window in windows {
        let start = bucket_start(window.start, width);
        if parts.last().is_none_or(|(last, _)| *last != start) {
            parts.push((start, Sum::new(meter)));
        }
        if let Some((_, sum)) = parts.last_mut() {
            sum.add(window);
        }
    }
    let mut line = Vec::with_capacity(parts.len());
    let mut end = None;
    for (start, sum) in parts {
        if let Some(at) = end.filter(|end| *end < start) {
            line.push(Point { at, value: None });
        }
        let at = start.max(from);
        line.push(Point {
            at,
            value: known(&sum),
        });
        end = Some(start + width);
    }
    if let Some(at) = end.filter(|end| *end < to) {
        line.push(Point { at, value: None });
    }
    line
}

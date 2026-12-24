// SPDX-License-Identifier: Apache-2.0
//! Several calendars as one.
//!
//! # Upstream: `homeassistant/components/group/calendar.py`

use crate::feed::{Calendar, Event};
use cave_home_hub::Clock;
use std::sync::Arc;
use time::OffsetDateTime;

/// What a calendar of the home is made of: what somebody has read of it, or of
/// all that are in a group.
#[derive(Clone)]
pub struct Read(Vec<Arc<Calendar>>);

impl Read {
    /// `None` if there is nothing in it.
    pub fn of(calendars: Vec<Arc<Calendar>>) -> Option<Self> {
        (!calendars.is_empty()).then_some(Self(calendars))
    }

    /// Whether it is made of the same as `other`, and none was read again since.
    pub fn is(&self, other: &Self) -> bool {
        let mut pairs = self.0.iter().zip(&other.0);
        self.0.len() == other.0.len() && pairs.all(|(one, other)| Arc::ptr_eq(one, other))
    }

    /// The events that are at some time between `from` and `to`, in the order in
    /// which they begin and end, and not more than `most`.
    pub fn events(
        &self,
        clock: &Clock,
        from: OffsetDateTime,
        to: OffsetDateTime,
        most: usize,
    ) -> Vec<Event> {
        let calendars = self.0.iter();
        let events = calendars.flat_map(|calendar| calendar.events(clock, from, to, most));
        let mut events: Vec<Event> = events.collect();
        events.sort_by_key(|event| (event.start, event.end));
        events.truncate(most);
        events
    }

    /// The first event that is not over at `now`.
    pub fn next(&self, clock: &Clock, now: OffsetDateTime) -> Option<Event> {
        let calendars = self.0.iter();
        let next = calendars.filter_map(|calendar| calendar.next(clock, now));
        next.min_by_key(|event| (event.start, event.end))
    }
}

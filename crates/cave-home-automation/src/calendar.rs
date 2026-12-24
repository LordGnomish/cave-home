// SPDX-License-Identifier: Apache-2.0
//! What rules know about the calendars of a home.
//!
//! The engine has none. A home that has some says so
//! ([`StateMachine::set_calendars`](crate::state::StateMachine::set_calendars)),
//! and is asked by a `trigger: calendar` what comes next.
//!
//! # Upstream: `homeassistant/components/calendar/trigger.py`

use serde_json::{Map, Value};
use time::OffsetDateTime;

/// An event in a calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEvent {
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
    /// What a template finds in `trigger.calendar_event`: `summary`, `start`,
    /// `end`, `all_day` and so on.
    pub said: Map<String, Value>,
}

/// The calendars of a home. They are asked each time, at least once a minute
/// for each trigger, and from a thread on which it is allowed to take some time.
pub trait Calendars: Send + Sync {
    /// The events of `entity_id` that are at some time between `from` and `to`,
    /// in the order in which they begin. `None` if there is no such calendar,
    /// or nobody has read it yet.
    fn events(
        &self,
        entity_id: &str,
        from: OffsetDateTime,
        to: OffsetDateTime,
    ) -> Option<Vec<CalendarEvent>>;
}

// SPDX-License-Identifier: Apache-2.0
//! What rules know about the calendars of a home.
//!
//! The engine has none. A home that has some says so
//! ([`StateMachine::set_calendars`](crate::state::StateMachine::set_calendars)),
//! and is asked by a `trigger: calendar` what comes next.
//!
//! # Upstream: `homeassistant/components/calendar/trigger.py`

use std::fmt;
use std::sync::Arc;

use serde_json::{Map, Value};
use time::OffsetDateTime;

/// What a template finds about an event. It is only made for one that starts a
/// rule: there can be many events, and long texts in them.
#[derive(Clone)]
pub struct Said(Arc<dyn Fn() -> Map<String, Value> + Send + Sync>);

impl Said {
    pub fn new(say: impl Fn() -> Map<String, Value> + Send + Sync + 'static) -> Self {
        Self(Arc::new(say))
    }

    #[must_use]
    pub fn say(&self) -> Map<String, Value> {
        (self.0)()
    }
}

impl From<Map<String, Value>> for Said {
    fn from(said: Map<String, Value>) -> Self {
        Self::new(move || said.clone())
    }
}

/// Says nothing about what a family does.
impl fmt::Debug for Said {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Said").finish_non_exhaustive()
    }
}

/// An event in a calendar.
#[derive(Debug, Clone)]
pub struct CalendarEvent {
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
    /// What a template finds in `trigger.calendar_event`: `summary`, `start`,
    /// `end`, `all_day` and so on.
    pub said: Said,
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

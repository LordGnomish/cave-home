// SPDX-License-Identifier: Apache-2.0
//! A trigger that goes by a calendar.
//!
//! It asks the calendars of the home at least once a minute what comes next,
//! and sleeps until then. So a calendar that somebody changes needs to tell
//! nobody: what begins meanwhile starts the rule at the next look.
//!
//! What has begun before the rule was there does not start it, and nor does
//! what a restart of the home has slept through. A clock that is set changes
//! what is told in the way that it does for a time of day
//! (`clock/alarms.rs`).
//!
//! Home Assistant asks every fifteen minutes, and an event that is new and
//! begins before that starts nothing there.
//!
//! # Upstream: `homeassistant/components/calendar/trigger.py`
//!   (`CalendarEventListener`)

use std::sync::{Arc, Weak};
use std::time::Duration;

use minijinja::value::Value;
use time::{OffsetDateTime, PrimitiveDateTime};
use tokio::runtime::Handle;
use tokio::task::{AbortHandle, spawn_blocking};

use super::super::checks::targeted;
use super::super::plan::Aim;
use super::{Eye, Watch};
use crate::calendar::CalendarEvent;
use crate::clock::Clock;
use crate::error::{HassError, HassResult};
use crate::template::Span;

/// How long nobody looks at the calendars, and how late a start can be behind
/// a clock that was put forward.
const LOOK: Duration = Duration::from_secs(60);

const SECOND: time::Duration = time::Duration::SECOND;
const DAY: time::Duration = time::Duration::DAY;

/// How far an offset on the wall can be from the time that passes, and more.
const TURNED: time::Duration = time::Duration::hours(3);

/// Which edge of which events a trigger is for.
pub(super) struct Edge {
    name: String,
    aim: Aim,
    is_end: bool,
    offset: time::Duration,
}

impl Edge {
    pub fn new(name: &str, aim: &Aim, is_end: bool, offset: i64) -> Self {
        Self {
            name: name.to_owned(),
            aim: aim.clone(),
            is_end,
            offset: time::Duration::milliseconds(offset),
        }
    }

    /// When `event` starts the rule. The offset is one on the clock on the wall:
    /// twelve hours before nine are nine in the evening, also when the clocks are
    /// turned in between.
    fn moment(&self, event: &CalendarEvent, clock: &Clock) -> OffsetDateTime {
        let edge = if self.is_end { event.end } else { event.start };
        if self.offset.is_zero() {
            return edge;
        }
        let shown = clock.show(edge);
        let wall = PrimitiveDateTime::new(shown.date(), shown.time());
        let wall = wall.saturating_add(self.offset);
        wall.assume_offset(clock.offset_at(wall))
    }
}

/// The task that looks into the calendars. It ends when this is dropped.
pub(super) struct Reader(AbortHandle);

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Reader {
    /// # Errors
    /// There is no Tokio runtime here.
    pub fn new(watch: &Arc<Watch>) -> HassResult<Self> {
        let runtime = Handle::try_current().map_err(|_| {
            HassError::msg("a rule by a calendar can only be made in a Tokio runtime")
        })?;
        // What begins at this moment counts, however long it takes until the
        // task has its first turn.
        let course = Course::begin(watch);
        let task = runtime.spawn(keep(Arc::downgrade(watch), course));
        Ok(Self(task.abort_handle()))
    }
}

async fn keep(watch: Weak<Watch>, mut course: Course) {
    loop {
        let Some(watch) = watch.upgrade() else { return };
        let now = course.look(&watch);
        let since = course.since;
        // A calendar can have much in it. Everything else in the home goes on
        // while it is searched.
        let asked = spawn_blocking(move || (starts(&watch, since, now + LOOK), watch));
        let Ok((starts, watch)) = asked.await else {
            return;
        };
        let pause = course.hear(&watch, now, starts);
        // Counted from the look at the clock, and not from now.
        let next = watch.around.sm.clock().sleep_until(course.running + pause);
        drop(watch);
        next.await;
    }
}

/// An event that starts the rule.
struct Start {
    moment: OffsetDateTime,
    entity_id: String,
    event: CalendarEvent,
}

/// How far the trigger has come.
struct Course {
    /// The first moment that nobody has looked at yet.
    since: OffsetDateTime,
    /// What the clock showed at the last look, and how long it had been
    /// running.
    shown: OffsetDateTime,
    running: Duration,
    /// The events of the last day that have started the rule.
    begun: Vec<(OffsetDateTime, String, CalendarEvent)>,
    /// The log says already that there is no such calendar.
    is_told: bool,
}

impl Course {
    fn begin(watch: &Watch) -> Self {
        let (now, running) = watch.around.sm.clock().look();
        Self {
            since: now,
            shown: now,
            running,
            begun: Vec::new(),
            is_told: false,
        }
    }

    /// What the clock shows. What has begun since then has not started the rule
    /// yet.
    fn look(&mut self, watch: &Watch) -> OffsetDateTime {
        let clock = watch.around.sm.clock();
        let (now, running) = clock.look();
        let elapsed = running.saturating_sub(self.running);
        let back = self.shown + elapsed - now;
        (self.shown, self.running) = (now, running);
        if back >= SECOND {
            // What has not started the rule yet is still to come, also what has
            // begun since somebody has set the clock.
            self.since = now - elapsed;
        }
        if back >= DAY {
            self.begun.clear();
        }
        self.since = self.since.max(now - elapsed.max(LOOK));
        now
    }

    /// Starts the rule for everything of `starts` that is due at `now`, and says
    /// when to look again.
    fn hear(&mut self, watch: &Watch, now: OffsetDateTime, starts: Option<Vec<Start>>) -> Duration {
        let Some(starts) = starts else {
            if !self.is_told && watch.around.follower.is_on() {
                self.is_told = true;
                watch.around.warn(&HassError::msg(
                    "your home does not know the calendar of this rule yet",
                ));
            }
            return LOOK;
        };
        self.is_told = false;
        self.since = now + time::Duration::NANOSECOND;
        self.begun.retain(|(moment, ..)| *moment > now - 2 * DAY);
        let mut pause = LOOK;
        for start in starts {
            if start.moment > now {
                let left = Duration::try_from(start.moment - now);
                pause = left.unwrap_or_default().min(LOOK);
                break;
            }
            let Start {
                moment,
                entity_id,
                event,
            } = start;
            let key = (moment, entity_id, event);
            if self.begun.contains(&key) {
                continue;
            }
            let (_, entity_id, event) = &key;
            let fire = || watch.begins(entity_id, event);
            watch.around.bus.in_turn(&mut { fire });
            self.begun.push(key);
        }
        pause
    }
}

/// What starts the rule from `since` until `to`, in this order. `None` if there
/// is no calendar.
fn starts(watch: &Watch, since: OffsetDateTime, to: OffsetDateTime) -> Option<Vec<Start>> {
    let Eye::Calendar(edge) = &watch.eye else {
        return None;
    };
    let clock = watch.around.sm.clock();
    let calendars = watch.around.sm.calendars()?;
    // An event that ends at the first moment counts, and is over then.
    let turned = if edge.offset.is_zero() {
        time::Duration::ZERO
    } else {
        TURNED
    };
    let from = since.saturating_sub(edge.offset + SECOND + turned);
    let until = to.saturating_sub(edge.offset).saturating_add(turned);
    let is_fixed = edge.aim.area_ids.is_empty() && edge.aim.device_ids.is_empty();
    let entity_ids = if is_fixed {
        edge.aim.entity_ids.clone()
    } else {
        let there = targeted(&edge.aim, &watch.around.sm).into_iter();
        there.map(|(state, _)| state.entity_id).collect()
    };
    let mut starts = Vec::new();
    let mut is_known = entity_ids.is_empty();
    for entity_id in entity_ids {
        let Some(events) = calendars.events(&entity_id, from, until) else {
            continue;
        };
        is_known = true;
        starts.extend(events.into_iter().map(|event| Start {
            moment: edge.moment(&event, clock),
            entity_id: entity_id.clone(),
            event,
        }));
    }
    starts.retain(|start| (since..=to).contains(&start.moment));
    starts.sort_by_key(|start| start.moment);
    is_known.then_some(starts)
}

impl Watch {
    fn begins(&self, entity_id: &str, event: &CalendarEvent) {
        let Eye::Calendar(edge) = &self.eye else {
            return;
        };
        if self.memory.lock().is_over {
            return;
        }
        let mut said = self.introduction();
        let kind = if edge.is_end { "end" } else { "start" };
        said.extend([
            ("platform".to_owned(), Value::from(edge.name.clone())),
            ("event".to_owned(), Value::from(kind)),
            ("offset".to_owned(), Value::from_object(Span(edge.offset))),
            ("entity_id".to_owned(), Value::from(entity_id)),
            (
                "calendar_event".to_owned(),
                Value::from_serialize(&event.said),
            ),
            (
                "description".to_owned(),
                Value::from("calendar event state change"),
            ),
        ]);
        self.fire(None, said);
    }
}

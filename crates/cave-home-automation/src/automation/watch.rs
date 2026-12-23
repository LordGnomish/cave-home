// SPDX-License-Identifier: Apache-2.0
//! A trigger at work: it listens to the bus or waits for the clock, and
//! starts whoever follows it.

use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::Value;

use crate::automation::triggers::{Trigger, is_state_change_of, is_within, payload_state};
use crate::clock::Alarm;
use crate::context::Context;
use crate::error::HassResult;
use crate::event_bus::{Event, EventBus, ListenerFn, ListenerHandle, MATCH_ALL};
use crate::state::StateMachine;
use crate::template::Template;

/// Who follows a trigger: a rule, or a step of one that waits for it.
pub trait Follower: Send + Sync {
    /// The trigger has fired. `context` is that of the event it reacts to.
    ///
    /// Until this returns the trigger can neither fire again nor be dropped,
    /// so it does not wait for anything and leaves the trigger alone.
    fn start(&self, context: Context);
}

/// A trigger that is attached to a home. It ends when this is dropped: from
/// then on it starts nobody any more.
///
/// # Upstream: `homeassistant/helpers/trigger.py::async_initialize_triggers`
#[must_use = "a trigger that nobody holds has ended"]
pub struct Attached {
    watch: Arc<Watch>,
    // One of the two calls the watch, for as long as it is held.
    _listener: Option<ListenerHandle>,
    _alarm: Option<Alarm>,
}

impl Attached {
    /// Has `trigger` watch the home of `sm` and `bus`, with the states of this
    /// moment, and start `follower`.
    ///
    /// # Errors
    /// The trigger can never fire as it stands there, or there is no Tokio
    /// runtime for one that goes by the clock.
    pub fn new(
        trigger: &Trigger,
        sm: &Arc<StateMachine>,
        bus: &Arc<dyn EventBus>,
        follower: Arc<dyn Follower>,
    ) -> HassResult<Self> {
        let times = trigger.times()?;
        let watch = Arc::new(Watch::new(trigger.clone(), sm.clone(), follower));
        let (listener, alarm) = if let Some(times) = times {
            let (watch, bus) = (watch.clone(), bus.clone());
            let ring = move || bus.in_turn(&mut || watch.is_time());
            (None, Some(sm.clock().alarm(times, ring)?))
        } else {
            let event_type = trigger.subscribed_event_type().unwrap_or(MATCH_ALL);
            let watch = watch.clone();
            let listener: ListenerFn = Arc::new(move |event: &Event| watch.see(event));
            (Some(bus.async_listen_dyn(event_type, listener)), None)
        };
        Ok(Self {
            watch,
            _listener: listener,
            _alarm: alarm,
        })
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        // Whoever is about to start the follower does so before this, or not
        // at all.
        self.watch.memory.lock().is_over = true;
    }
}

/// A trigger, with what it remembers between two events.
///
/// Only what is new starts a rule. A state trigger finds both sides of a
/// change in the event; a `numeric_state` or `template` trigger has to know
/// whether it held before. It is armed while it does not hold, and only an
/// armed one reacts. What holds already when the watch begins has not
/// become so, and what cannot be told at that moment (an entity without a
/// state, a template with an error) does not arm it either.
///
/// # Upstream: `homeassistant/components/homeassistant/triggers/numeric_state.py`
///   (`armed_entities`) and `homeassistant/components/template/trigger.py` (`armed`)
struct Watch {
    trigger: Trigger,
    sm: Arc<StateMachine>,
    follower: Arc<dyn Follower>,
    memory: Mutex<Memory>,
}

struct Memory {
    armed: bool,
    /// Nobody holds the trigger any more.
    is_over: bool,
}

impl Watch {
    /// Begins to watch, with the states of this moment.
    fn new(trigger: Trigger, sm: Arc<StateMachine>, follower: Arc<dyn Follower>) -> Self {
        let armed = match &trigger {
            Trigger::NumericState {
                entity_id,
                above,
                below,
            } => sm
                .get(entity_id)
                .is_some_and(|s| is_within(&s.state, *above, *below) == Some(false)),
            Trigger::Template { value_template } => Template::new(value_template, sm.clone())
                .render_bool(&Value::Null)
                .is_ok_and(|holds| !holds),
            _ => true,
        };
        Self {
            trigger,
            sm,
            follower,
            memory: Mutex::new(Memory {
                armed,
                is_over: false,
            }),
        }
    }

    /// `event` was fired.
    fn see(&self, event: &Event) {
        let mut memory = self.memory.lock();
        if !memory.is_over && self.reacts(event, &mut memory).unwrap_or(false) {
            self.follower.start(event.context.clone());
        }
    }

    /// The clock shows the time of the trigger.
    fn is_time(&self) {
        let memory = self.memory.lock();
        if !memory.is_over {
            self.follower.start(Context::new());
        }
        drop(memory);
    }

    /// Whether the trigger reacts to `event`.
    fn reacts(&self, event: &Event, memory: &mut Memory) -> HassResult<bool> {
        match &self.trigger {
            Trigger::NumericState { entity_id, .. }
                if !is_state_change_of(event, entity_id)
                    || payload_state(event, "new_state").is_none() =>
            {
                Ok(false)
            }
            Trigger::NumericState { .. } | Trigger::Template { .. } => {
                let holds = self.trigger.matches(event, Some(&self.sm))?;
                let was_armed = std::mem::replace(&mut memory.armed, !holds);
                Ok(holds && was_armed)
            }
            _ => self.trigger.matches(event, Some(&self.sm)),
        }
    }
}

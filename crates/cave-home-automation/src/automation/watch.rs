// SPDX-License-Identifier: Apache-2.0
//! A trigger at work: it listens to the bus or waits for the clock, and
//! starts whoever follows it.
//!
//! # What has to last
//!
//! With [`Trigger::Lasting`] a trigger that fires begins a wait instead, and
//! the follower starts at its end. A change that ends what has to last ends
//! the wait. Each trigger that waits has one timer. Nothing of this is kept
//! for a restart: Home Assistant begins from nothing then as well.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::Value;
use tokio::task::AbortHandle;

use crate::automation::triggers::{Trigger, is_state_change_of, is_within, payload_state};
use crate::clock::Alarm;
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::{Event, EventBus, ListenerFn, ListenerHandle, MATCH_ALL};
use crate::state::StateMachine;
use crate::template::{Template, is_yes};

/// Who follows a trigger: a rule, or a step of one that waits for it.
pub trait Follower: Send + Sync {
    /// The id of the rule, for the log.
    fn name(&self) -> &str;

    /// Whether anything can start it at the moment. While nothing can, the
    /// trigger begins no wait.
    fn is_on(&self) -> bool {
        true
    }

    /// The trigger has fired. `context` is that of the event it reacts to.
    ///
    /// Another thread may drop the trigger or
    /// [end its wait](Attached::stop_waiting) at this very time, and it is
    /// called all the same. A follower that must not start then sees to that
    /// itself.
    fn start(self: Arc<Self>, context: Context);
}

/// A trigger that is attached to a home. It ends when this is dropped.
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
        let (trigger, lasting) = match trigger {
            Trigger::Lasting {
                trigger,
                milliseconds,
            } => (can_last(trigger)?, Duration::from_millis(*milliseconds)),
            other => (other, Duration::ZERO),
        };
        let moments = trigger.moments()?;
        let watch = Arc::new(Watch::new(
            trigger.clone(),
            lasting,
            sm.clone(),
            bus.clone(),
            follower,
        ));
        watch.look();
        let (listener, alarm) = if let Some(moments) = moments {
            let watch = watch.clone();
            let ring = move || watch.bus.in_turn(&mut || watch.is_time());
            (None, Some(sm.clock().alarm(moments, ring)?))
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

    /// Ends the wait for what has to last, if there is one. The trigger goes
    /// on watching.
    pub fn stop_waiting(&self) {
        self.watch.memory.lock().waits.end();
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        // The bus may be in the middle of an event, and tell the watch of it
        // all the same.
        let mut memory = self.watch.memory.lock();
        memory.is_over = true;
        memory.waits.end();
    }
}

/// `trigger`, if what it describes can last.
fn can_last(trigger: &Trigger) -> HassResult<&Trigger> {
    match trigger {
        Trigger::State { .. } | Trigger::NumericState { .. } | Trigger::Template { .. } => {
            Ok(trigger)
        }
        _ => Err(HassError::ConfigInvalid(
            "only a state, a number or a template can last".into(),
        )),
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
    /// That of a `template` trigger.
    template: Option<Template>,
    /// How long it has to last.
    lasting: Duration,
    sm: Arc<StateMachine>,
    bus: Arc<dyn EventBus>,
    follower: Arc<dyn Follower>,
    memory: Mutex<Memory>,
}

#[derive(Default)]
struct Memory {
    armed: bool,
    /// The log says already that there is no answer.
    is_told: bool,
    /// The state that has to last.
    state: Option<String>,
    /// What the template said last.
    answer: Answer,
    waits: Waits,
    /// Nobody holds the trigger any more.
    is_over: bool,
}

#[derive(Default, PartialEq, Eq)]
enum Answer {
    /// It has not been asked since the watch began.
    #[default]
    NotYet,
    Error,
    Text(String),
}

/// What an event means for a trigger.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Verdict {
    /// What had to last has not.
    ends: bool,
    /// It fires.
    fires: bool,
}

impl Verdict {
    const NOTHING: Self = Self {
        ends: false,
        fires: false,
    };
}

/// The starts that are to come. There can be more than one: see
/// [`Watch::judge_state`].
#[derive(Default)]
struct Waits {
    next: VecDeque<Wait>,
    timer: Option<AbortHandle>,
}

struct Wait {
    /// On the clock of the home, by how long it has been running.
    until: Duration,
    context: Context,
}

impl Waits {
    fn end(&mut self) {
        self.next.clear();
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

impl Watch {
    fn new(
        trigger: Trigger,
        lasting: Duration,
        sm: Arc<StateMachine>,
        bus: Arc<dyn EventBus>,
        follower: Arc<dyn Follower>,
    ) -> Self {
        let template = match &trigger {
            Trigger::Template { value_template } => Some(Template::new(value_template, sm.clone())),
            _ => None,
        };
        Self {
            trigger,
            template,
            lasting,
            sm,
            bus,
            follower,
            memory: Mutex::default(),
        }
    }

    /// Looks whether it holds at this moment. An entity without a state says
    /// nothing, and that is no error: its device may come later.
    fn look(&self) {
        let holds = match (&self.trigger, &self.template) {
            (
                Trigger::NumericState {
                    entity_id,
                    above,
                    below,
                },
                _,
            ) => {
                let state = self.sm.get(entity_id);
                state.map(|s| is_within(entity_id, &s.state, *above, *below))
            }
            (_, Some(template)) => Some(template.render_bool(&Value::Null)),
            _ => None,
        };
        let mut memory = self.memory.lock();
        match holds {
            Some(Ok(holds)) => memory.armed = !holds,
            Some(Err(error)) => self.tell(&mut memory, &error),
            None => {}
        }
        drop(memory);
    }

    /// Says in the log that there is no answer, once until there is one again:
    /// a template is asked at every change in the home. Nobody looks for the
    /// reason why a rule does nothing that is turned off.
    fn tell(&self, memory: &mut Memory, error: &HassError) {
        if self.follower.is_on() && !std::mem::replace(&mut memory.is_told, true) {
            tracing::warn!(
                target: "cave_home_automation::triggers",
                automation = %self.follower.name(),
                %error,
                "a trigger has no answer and starts nothing until it has one"
            );
        }
    }

    /// `event` was fired.
    fn see(self: &Arc<Self>, event: &Event) {
        let mut memory = self.memory.lock();
        if memory.is_over {
            return;
        }
        let verdict = self.judge(event, &mut memory);
        if verdict.ends {
            memory.waits.end();
        }
        let is_time = self.lasting.is_zero();
        if verdict.fires && !is_time && self.follower.is_on() {
            self.begin_wait(&mut memory, event.context.clone());
        }
        // The follower tells the home that it starts, and this hears of it too.
        drop(memory);
        if verdict.fires && is_time {
            self.follower.clone().start(event.context.clone());
        }
    }

    /// The clock shows the time of the trigger.
    fn is_time(&self) {
        let is_over = self.memory.lock().is_over;
        if !is_over {
            self.follower.clone().start(Context::new());
        }
    }

    fn begin_wait(self: &Arc<Self>, memory: &mut Memory, context: Context) {
        let until = self.sm.clock().running() + self.lasting;
        memory.waits.next.push_back(Wait { until, context });
        if memory.waits.next.len() == 1 {
            let timer = tokio::spawn(self.clone().keep_waiting(until));
            memory.waits.timer = Some(timer.abort_handle());
        }
    }

    /// The timer of the waits.
    async fn keep_waiting(self: Arc<Self>, mut until: Duration) {
        loop {
            self.sm.clock().sleep_until(until).await;
            let mut next = None;
            self.bus.in_turn(&mut || next = self.end_waits());
            match next {
                Some(next) => until = next,
                None => return,
            }
        }
    }

    /// Starts the follower for every wait whose time is up, and says until
    /// when to wait for the next.
    fn end_waits(&self) -> Option<Duration> {
        let now = self.sm.clock().running();
        loop {
            let mut memory = self.memory.lock();
            let until = memory.waits.next.front()?.until;
            if until > now {
                return Some(until);
            }
            let wait = memory.waits.next.pop_front();
            drop(memory);
            if let Some(wait) = wait {
                self.follower.clone().start(wait.context);
            }
        }
    }

    fn judge(&self, event: &Event, memory: &mut Memory) -> Verdict {
        match &self.trigger {
            Trigger::State {
                entity_id,
                from,
                to,
            } if is_state_change_of(event, entity_id) => {
                self.judge_state(event, (from.as_deref(), to.as_deref()), memory)
            }
            Trigger::NumericState { entity_id, .. } if is_state_change_of(event, entity_id) => {
                self.judge_number(event, memory)
            }
            Trigger::State { .. } | Trigger::NumericState { .. } => Verdict::NOTHING,
            Trigger::Template { .. } => self.judge_template(event, memory),
            _ => Verdict {
                ends: false,
                fires: self.matches(event).unwrap_or(false),
            },
        }
    }

    fn matches(&self, event: &Event) -> HassResult<bool> {
        self.trigger.matches(event, Some(&self.sm))
    }

    /// A state that is `to` has to stay that, and one that has left `from`
    /// must not come back to it.
    ///
    /// Without the two every change counts, and each has its own time: a new
    /// state ends that of the one before, a new attribute does not
    /// (`state_automation_listener`, `triggers/state.py`).
    fn judge_state(
        &self,
        event: &Event,
        (from, to): (Option<&str>, Option<&str>),
        memory: &mut Memory,
    ) -> Verdict {
        let state = payload_state(event, "new_state");
        let lasts = match (from, to) {
            (Some(from), None) => state.is_some_and(|state| state != from),
            _ => state.is_some() && state == memory.state.as_deref(),
        };
        let fires = self.matches(event).unwrap_or(false);
        if fires {
            memory.state = state.map(str::to_owned);
        }
        Verdict {
            ends: !lasts,
            fires,
        }
    }

    /// A value that is not there or is no number is not inside the limits,
    /// and only a number outside of them arms the trigger.
    fn judge_number(&self, event: &Event, memory: &mut Memory) -> Verdict {
        const ENDS: Verdict = Verdict {
            ends: true,
            fires: false,
        };
        if payload_state(event, "new_state").is_none() {
            return ENDS;
        }
        match self.matches(event) {
            Ok(holds) => {
                memory.is_told = false;
                let armed = std::mem::replace(&mut memory.armed, !holds);
                Verdict {
                    ends: !holds,
                    fires: holds && armed,
                }
            }
            Err(error) => {
                self.tell(memory, &error);
                ENDS
            }
        }
    }

    /// Only an answer that is another one than the last counts. It ends what
    /// had to last even if both are a yes, and the trigger waits for a no
    /// then. An error is neither, and leaves everything as it is.
    fn judge_template(&self, event: &Event, memory: &mut Memory) -> Verdict {
        let Some(template) = &self.template else {
            return Verdict::NOTHING;
        };
        let variables = serde_json::to_value(event).unwrap_or(Value::Null);
        let answer = match template.render(&variables) {
            Ok(text) => Answer::Text(text),
            Err(error) => {
                self.tell(memory, &error);
                Answer::Error
            }
        };
        if answer == memory.answer {
            return Verdict::NOTHING;
        }
        memory.answer = answer;
        let Answer::Text(text) = &memory.answer else {
            return Verdict::NOTHING;
        };
        memory.is_told = false;
        let holds = is_yes(text);
        let armed = std::mem::replace(&mut memory.armed, !holds);
        Verdict {
            ends: true,
            fires: holds && armed,
        }
    }
}

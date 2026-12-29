// SPDX-License-Identifier: Apache-2.0
//! A trigger at work: it listens to the bus or waits for the clock, and
//! starts whoever follows it.
//!
//! # What has to last
//!
//! A trigger with a `lasting` that fires begins a wait instead, and the
//! follower starts at its end. A change that ends what has to last ends the
//! wait. Each trigger that waits has one timer. Nothing of this is kept for a
//! restart: Home Assistant begins from nothing then as well.
//!
//! # Several entities
//!
//! Each entity of a trigger is watched by itself ([`Watch`]), and what one of
//! them does ends no wait for another.

mod calendars;

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use minijinja::value::Value;
use parking_lot::Mutex;
use serde_json::Value as Json;
use time::OffsetDateTime;
use tokio::task::AbortHandle;

use super::cause::Cause;
use super::checks::{
    Measure, Said, duration, has_one_of, is_enabled, is_same, is_targeted, is_there, kind_of,
    said_by, targeted, value_of,
};
use super::circles::CALM;
use super::places::zone_event;
use super::plan::{
    Aim, At, Change, EntityWatch, Kind, Length, Limit, Named, PlannedTrigger, Side, Watched, Which,
};
use super::triggers::{Trigger, fits};
use crate::clock::{Alarm, Clock, Moments, SunTime, Weekday};
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::{
    EVENT_HASS_START, EVENT_HASS_STOP, EVENT_STATE_CHANGED, Event, EventBus, ListenerFn,
    ListenerHandle, MATCH_ALL,
};
use crate::state::{State, StateMachine, valid_entity_id};
use crate::template::seen::Seen;
use crate::template::{self, Span, Stamp, Template, Variables, is_yes, states};

/// How long a template that goes through many entities has between two looks.
const PAUSE: Duration = Duration::from_secs(1);

/// What a trigger says to whoever follows it.
#[derive(Clone)]
pub struct Firing {
    /// That of the event it reacts to.
    pub context: Option<Context>,
    /// `trigger`, and the variables of the trigger itself.
    pub variables: Variables,
    /// It has [waited](CALM) for that (`for`).
    pub is_calm: bool,
}

/// Who follows a trigger: a rule, or a step of one that waits for it.
pub trait Follower: Send + Sync {
    /// The id of the rule, for the log.
    fn id(&self) -> &str;

    /// Whether anything can start it at the moment. While nothing can, the
    /// trigger begins no wait.
    fn is_on(&self) -> bool {
        true
    }

    /// The trigger has fired.
    ///
    /// Another thread may drop the trigger or
    /// [end its wait](Attached::stop_waiting) at this very time, and it is
    /// called all the same. A follower that must not start then sees to that
    /// itself.
    fn start(self: Arc<Self>, firing: Firing);
}

/// The home a trigger watches, and who follows it.
#[derive(Clone)]
pub struct Around {
    pub sm: Arc<StateMachine>,
    pub bus: Arc<dyn EventBus>,
    pub follower: Arc<dyn Follower>,
    /// What its templates know besides the states.
    pub variables: Variables,
}

/// A trigger that is attached to a home. It ends when this is dropped.
///
/// # Upstream: `homeassistant/helpers/trigger/__init__.py::async_initialize_triggers`
#[must_use = "a trigger that nobody holds has ended"]
pub struct Attached {
    watches: Vec<Watching>,
}

/// One watch, and what calls it for as long as it is held.
struct Watching {
    watch: Arc<Watch>,
    _listener: Option<ListenerHandle>,
    _alarm: Option<Alarm>,
    _reader: Option<calendars::Reader>,
}

impl Attached {
    /// Has `trigger` watch the home, with the states of this moment, and start
    /// the follower. One that is turned off does nothing.
    ///
    /// # Errors
    /// The trigger can never fire as it stands there, or there is no Tokio
    /// runtime for one that goes by the clock.
    pub fn new(trigger: &PlannedTrigger, around: &Around) -> HassResult<Self> {
        let is_on = trigger.enabled.as_ref().map(|enabled| {
            is_enabled(enabled, &around.sm, &around.variables).unwrap_or_else(|error| {
                around.warn(&error);
                false
            })
        });
        if is_on == Some(false) {
            return Ok(Self {
                watches: Vec::new(),
            });
        }
        let label = Arc::new(Label {
            id: trigger
                .id
                .clone()
                .unwrap_or_else(|| trigger.idx.to_string()),
            idx: trigger.idx,
            alias: trigger.alias.clone(),
            variables: trigger.variables.clone(),
        });
        let mut watches = Vec::new();
        for (eye, lasting) in eyes(&trigger.watched, around)? {
            watches.push(Watching::new(eye, lasting, label.clone(), around)?);
        }
        Ok(Self { watches })
    }

    /// Ends the waits for what has to last, if there are any. The trigger goes
    /// on watching.
    pub fn stop_waiting(&self) {
        for Watching { watch, .. } in &self.watches {
            watch.memory.lock().end_waits();
            for member in watch.members.lock().values() {
                member.memory.lock().end_waits();
            }
        }
    }

    /// A trigger for a template that has not been true so far.
    pub fn armed(self) -> Self {
        for watching in &self.watches {
            watching.watch.memory.lock().armed = true;
        }
        self
    }

    /// Whether its template says `true`, in upper or lower case.
    pub fn says_true(&self) -> bool {
        self.watches.iter().any(|watching| {
            let memory = watching.watch.memory.lock();
            matches!(&memory.answer, Answer::Text(text) if text.eq_ignore_ascii_case("true"))
        })
    }
}

impl Around {
    fn warn(&self, error: &HassError) {
        tracing::warn!(
            target: "cave_home_automation::triggers",
            automation = %self.follower.id(),
            %error,
            "a trigger has no answer and starts nothing until it has one — look at how it is \
             written"
        );
    }
}

/// How a trigger is called.
struct Label {
    id: String,
    idx: usize,
    alias: Option<String>,
    variables: Named,
}

/// What one watch looks at.
enum Eye {
    State {
        entity_id: String,
        attribute: Option<String>,
        from: Side,
        to: Side,
    },
    Number {
        entity_id: String,
        attribute: Option<String>,
        above: Option<Limit>,
        below: Option<Limit>,
        value_template: Option<String>,
    },
    Template(Template),
    /// A time of day, on some days.
    Hour {
        trigger: Trigger,
        weekday: Vec<Weekday>,
    },
    Pattern(Trigger),
    /// The time an entity says, and so much later or earlier.
    HourOf {
        entity_id: String,
        offset: i64,
        weekday: Vec<Weekday>,
    },
    Event {
        event_type: String,
        data: Option<Json>,
        context: Option<Json>,
    },
    Zone {
        entity_ids: Vec<String>,
        zone: String,
        is_left: bool,
    },
    Home {
        is_stop: bool,
    },
    Calendar(calendars::Edge),
    /// One of these comes into a state.
    Entities {
        name: String,
        aim: Aim,
        /// Those it looks at. `None` for those that are in the rooms and
        /// devices of `aim` when one of them changes.
        entity_ids: Option<Vec<String>>,
        change: Change,
        which: Which,
    },
}

/// The watches of a trigger, each with what has to last.
fn eyes(watched: &Watched, around: &Around) -> HassResult<Vec<(Eye, Option<Length>)>> {
    Ok(match watched {
        Watched::State {
            entity_ids,
            attribute,
            from,
            to,
            lasting,
        } => {
            let eye = |entity_id: &String| Eye::State {
                entity_id: entity_id.clone(),
                attribute: attribute.clone(),
                from: from.clone(),
                to: to.clone(),
            };
            let eyes = entity_ids.iter().map(eye);
            eyes.map(|eye| (eye, lasting.clone())).collect()
        }
        Watched::NumericState {
            entity_ids,
            attribute,
            above,
            below,
            value_template,
            lasting,
        } => {
            let eye = |entity_id: &String| Eye::Number {
                entity_id: entity_id.clone(),
                attribute: attribute.clone(),
                above: above.clone(),
                below: below.clone(),
                value_template: value_template.clone(),
            };
            let eyes = entity_ids.iter().map(eye);
            eyes.map(|eye| (eye, lasting.clone())).collect()
        }
        Watched::Template {
            value_template,
            lasting,
        } => {
            let template = Template::new(value_template, around.sm.clone());
            vec![(Eye::Template(template), lasting.clone())]
        }
        Watched::Time { at, weekday } => {
            let eyes = at.iter().map(|at| Ok((hour(at, weekday, around)?, None)));
            eyes.collect::<HassResult<_>>()?
        }
        Watched::TimePattern {
            hours,
            minutes,
            seconds,
        } => {
            let pattern = Trigger::TimePattern {
                hours: hours.clone(),
                minutes: minutes.clone(),
                seconds: seconds.clone(),
            };
            vec![(Eye::Pattern(pattern), None)]
        }
        Watched::Event {
            event_types,
            event_data,
            context,
        } => {
            let eyes = events(event_types, [event_data, context], around)?;
            eyes.into_iter().map(|eye| (eye, None)).collect()
        }
        Watched::Zone {
            entity_ids,
            zone,
            is_left,
        } => {
            let eye = Eye::Zone {
                entity_ids: entity_ids.clone(),
                zone: zone.clone(),
                is_left: *is_left,
            };
            vec![(eye, None)]
        }
        Watched::Homeassistant { is_stop } => vec![(Eye::Home { is_stop: *is_stop }, None)],
        Watched::Calendar {
            name,
            aim,
            is_end,
            offset,
        } => {
            let edge = calendars::Edge::new(name, aim, *is_end, *offset);
            vec![(Eye::Calendar(edge), None)]
        }
        Watched::Entities(watch) => of_kind(watch),
    })
}

/// The watches for the entities of a kind: `light.turned_on`.
fn of_kind(watch: &EntityWatch) -> Vec<(Eye, Option<Length>)> {
    let EntityWatch {
        name,
        aim,
        change,
        which,
        lasting,
    } = watch;
    let eye = |entity_ids: Option<Vec<String>>| Eye::Entities {
        name: name.clone(),
        aim: aim.clone(),
        entity_ids,
        change: change.clone(),
        which: *which,
    };
    let is_fixed = aim.area_ids.is_empty() && aim.device_ids.is_empty();
    let ids = is_fixed.then(|| aim.entity_ids.clone());
    let each: Vec<Eye> = match (which, ids) {
        (Which::Any, Some(ids)) => {
            let ids = ids.into_iter();
            ids.map(|id| eye(Some(vec![id]))).collect()
        }
        (_, ids) => vec![eye(ids)],
    };
    each.into_iter().map(|eye| (eye, lasting.clone())).collect()
}

/// The events `event_types`, with the data and the context they have to have.
fn events(
    event_types: &[String],
    [data, context]: [&Option<Json>; 2],
    around: &Around,
) -> HassResult<Vec<Eye>> {
    let fill = |value: &Json| template::filled_in_before(value, &around.sm, &around.variables);
    let data = data.as_ref().map(fill).transpose()?;
    let context = context.as_ref().map(fill).transpose()?;
    let eye = |event_type: &String| {
        let event_type = match fill(&Json::String(event_type.clone()))? {
            Json::String(event_type) => event_type,
            other => other.to_string(),
        };
        Ok(Eye::Event {
            event_type,
            data: data.clone(),
            context: context.clone(),
        })
    };
    event_types.iter().map(eye).collect()
}

fn hour(at: &At, weekday: &[Weekday], around: &Around) -> HassResult<Eye> {
    let weekday = weekday.to_vec();
    match at {
        At::Entity { entity_id, offset } => Ok(Eye::HourOf {
            entity_id: entity_id.clone(),
            offset: *offset,
            weekday,
        }),
        At::Text(text) => {
            let asked = Json::String(text.clone());
            let asked = template::filled_in_before(&asked, &around.sm, &around.variables)?;
            let text = asked
                .as_str()
                .map_or_else(|| asked.to_string(), str::to_owned);
            if valid_entity_id(&text) {
                return Ok(Eye::HourOf {
                    entity_id: text,
                    offset: 0,
                    weekday,
                });
            }
            Ok(Eye::Hour {
                trigger: Trigger::Time { at: text },
                weekday,
            })
        }
    }
}

impl Watching {
    fn new(
        eye: Eye,
        lasting: Option<Length>,
        label: Arc<Label>,
        around: &Around,
    ) -> HassResult<Self> {
        let times = match &eye {
            Eye::Hour { trigger, weekday } if weekday.is_empty() => trigger.moments()?,
            Eye::Hour {
                trigger: Trigger::Time { at },
                weekday,
            } => Trigger::Weekly {
                at: at.clone(),
                weekday: weekday.clone(),
            }
            .moments()?,
            Eye::Hour { trigger, .. } | Eye::Pattern(trigger) => trigger.moments()?,
            _ => None,
        };
        let event_type = match &eye {
            // To every event, as before: other parts of the program see by that
            // listener that a rule waits.
            Eye::Event { .. } => MATCH_ALL.to_owned(),
            Eye::Zone { is_left, .. } => zone_event(*is_left).to_owned(),
            Eye::Home { is_stop: false } => EVENT_HASS_START.to_owned(),
            Eye::Home { is_stop: true } => EVENT_HASS_STOP.to_owned(),
            _ => EVENT_STATE_CHANGED.to_owned(),
        };
        let watch = Arc::new(Watch {
            eye,
            lasting,
            label,
            around: around.clone(),
            memory: Mutex::default(),
            rings: Mutex::default(),
            members: Mutex::default(),
        });
        watch.safely(|| watch.look());
        if matches!(watch.eye, Eye::Calendar(_)) {
            return Ok(Self {
                _reader: Some(calendars::Reader::new(&watch)?),
                watch,
                _listener: None,
                _alarm: None,
            });
        }
        if let Some(times) = times {
            let clock = around.sm.clock().clone();
            let ring = watch.clone();
            let ring = move || ring.safely(|| ring.around.bus.in_turn(&mut || ring.is_time(None)));
            return Ok(Self {
                watch,
                _listener: None,
                _alarm: Some(clock.alarm(times, ring)?),
                _reader: None,
            });
        }
        let see = watch.clone();
        let listener: ListenerFn = Arc::new(move |event: &Event| see.safely(|| see.see(event)));
        let listener = around.bus.async_listen_dyn(&event_type, listener);
        Ok(Self {
            watch,
            _listener: Some(listener),
            _alarm: None,
            _reader: None,
        })
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        // The bus may be in the middle of an event, and tell the watch of it
        // all the same.
        self.watch.end();
        let members = std::mem::take(&mut *self.watch.members.lock());
        for member in members.values() {
            member.end();
        }
        let ring = self.watch.rings.lock().take();
        drop(ring);
    }
}

/// A trigger for one thing, with what it remembers between two events.
///
/// Only what is new starts a rule. A state trigger finds both sides of a
/// change in the event; one for a number or a template has to know whether it
/// held before. It is armed while it does not hold, and only an armed one
/// reacts. What holds already when the watch begins has not become so, and
/// what cannot be told at that moment (an entity without a state, a template
/// with an error) does not arm it either.
///
/// # Upstream: `homeassistant/components/homeassistant/triggers/numeric_state.py`
///   (`armed_entities`) and `homeassistant/components/template/trigger.py` (`armed`)
struct Watch {
    eye: Eye,
    /// How long it has to last.
    lasting: Option<Length>,
    label: Arc<Label>,
    around: Around,
    memory: Mutex<Memory>,
    /// The alarm of a template that asks for the time, or for the time an
    /// entity says.
    rings: Mutex<Option<Alarm>>,
    /// For what is in a room: a watch for each of its entities that has
    /// changed so far, because each has to last by itself.
    members: Mutex<BTreeMap<String, Arc<Self>>>,
}

#[derive(Default)]
struct Memory {
    armed: bool,
    /// The log says already that there is no answer.
    is_told: bool,
    /// What has to last, or what must not come back.
    value: Option<Json>,
    /// What the template said last.
    answer: Answer,
    /// What it looked at then.
    seen: Seen,
    /// When it was asked last, by how long the clock has been running.
    asked_at: Duration,
    /// It is asked again in a moment.
    asks_later: Option<AbortHandle>,
    waits: Waits,
    /// Nobody holds the trigger any more.
    is_over: bool,
}

impl Memory {
    fn end_waits(&mut self) {
        self.waits.next.clear();
        if let Some(timer) = self.waits.timer.take() {
            timer.abort();
        }
    }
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
    const ENDS: Self = Self {
        ends: true,
        fires: false,
    };
}

/// The starts that are to come. There can be more than one: see
/// [`judge_state`].
#[derive(Default)]
struct Waits {
    next: VecDeque<Wait>,
    timer: Option<AbortHandle>,
}

struct Wait {
    /// On the clock of the home, by how long it has been running.
    until: Duration,
    firing: Firing,
    /// The rules that had led to it.
    cause: Cause,
}

/// The two sides of a change of a state.
#[derive(Default)]
struct Sides {
    old: Option<State>,
    new: Option<State>,
}

impl Sides {
    fn of(event: &Event) -> Self {
        let side = |name: &str| {
            let state = event.data.get(name).filter(|state| !state.is_null())?;
            state_in(state)
        };
        Self {
            old: side("old_state"),
            new: side("new_state"),
        }
    }
}

/// The state in an event. One that somebody else has sent may say less than
/// that of the home.
fn state_in(state: &Json) -> Option<State> {
    if let Ok(state) = serde_json::from_value(state.clone()) {
        return Some(state);
    }
    let text = state.get("state").and_then(Json::as_str)?;
    let id = state.get("entity_id").and_then(Json::as_str);
    State::new(id.unwrap_or("sensor.unnamed"), text, BTreeMap::new(), None).ok()
}

impl Watch {
    /// Does `step`, and goes on also if that ends in the middle: whoever
    /// reports a state or rings for others has nothing to do with this rule.
    fn safely(&self, step: impl FnOnce()) {
        if catch_unwind(AssertUnwindSafe(step)).is_err() {
            tracing::error!(
                target: "cave_home_automation::triggers",
                automation = %self.around.follower.id(),
                "something has gone wrong in this automation, and it does nothing this time"
            );
        }
    }

    fn end(&self) {
        let mut memory = self.memory.lock();
        memory.is_over = true;
        memory.end_waits();
        if let Some(task) = memory.asks_later.take() {
            task.abort();
        }
        drop(memory);
    }

    /// `event` is about something in the home, perhaps in the rooms of `aim`.
    fn see_in_rooms(self: &Arc<Self>, aim: &Aim, event: &Event) {
        let Some(id) = event.data.get("entity_id").and_then(Json::as_str) else {
            return;
        };
        let is_of_kind = |kind: &Kind| id.split_once('.').is_some_and(|(is, _)| is == kind.domain);
        if !aim.kinds.iter().any(is_of_kind) {
            return;
        }
        let Eye::Entities {
            name,
            change,
            which,
            ..
        } = &self.eye
        else {
            return;
        };
        // Only the one that has changed is looked up: everybody waits for this.
        let is_there = is_targeted(aim, id, &self.around.sm);
        if *which != Which::Any {
            if is_there {
                let there = targeted(aim, &self.around.sm).into_iter();
                let there: Vec<String> = there.map(|(state, _)| state.entity_id).collect();
                self.see_one_of(event, aim, &there);
            }
            return;
        }
        if !is_there {
            let gone = self.members.lock().remove(id);
            if let Some(member) = gone {
                member.end();
            }
            return;
        }
        let new = || {
            Arc::new(Self {
                eye: Eye::Entities {
                    name: name.clone(),
                    aim: aim.clone(),
                    entity_ids: Some(vec![id.to_owned()]),
                    change: change.clone(),
                    which: *which,
                },
                lasting: self.lasting.clone(),
                label: self.label.clone(),
                around: self.around.clone(),
                memory: Mutex::default(),
                rings: Mutex::default(),
                members: Mutex::default(),
            })
        };
        let mut members = self.members.lock();
        let member = members.entry(id.to_owned()).or_insert_with(new).clone();
        drop(members);
        // Nobody may hold the trigger any more since this began.
        if self.memory.lock().is_over {
            member.end();
        }
        member.see(event);
    }

    /// One of `entity_ids`, which are those of `aim`, has changed.
    fn see_one_of(self: &Arc<Self>, event: &Event, aim: &Aim, entity_ids: &[String]) {
        let Eye::Entities { change, which, .. } = &self.eye else {
            return;
        };
        let sides = Sides::of(event);
        self.judged(Some((event, &sides)), |_| {
            let of = Entities {
                aim,
                entity_ids,
                change,
                which: *which,
                sm: &self.around.sm,
            };
            of.judge(&sides)
        });
    }

    /// Looks whether it holds at this moment. An entity without a state says
    /// nothing, and that is no error: its device may come later.
    fn look(self: &Arc<Self>) {
        match &self.eye {
            Eye::Number { entity_id, .. } => {
                let Some(state) = self.around.sm.get(entity_id) else {
                    return;
                };
                let holds = self.number_holds(&state);
                let mut memory = self.memory.lock();
                match holds {
                    Ok(holds) => memory.armed = !holds,
                    Err(error) => self.tell(&mut memory, &error),
                }
                drop(memory);
            }
            Eye::Template(template) => {
                let (text, seen) = Seen::of(|| template.text(&self.around.variables));
                let mut memory = self.memory.lock();
                match text {
                    Ok(text) => {
                        memory.armed = !is_yes(&text);
                        memory.answer = Answer::Text(text);
                    }
                    Err(error) => {
                        memory.answer = Answer::Error;
                        self.tell(&mut memory, &error);
                    }
                }
                memory.asked_at = self.around.sm.clock().running();
                let goes_by_time = seen.time;
                memory.seen = seen;
                drop(memory);
                if goes_by_time {
                    self.ask_every_minute();
                }
            }
            Eye::HourOf { entity_id, .. } => {
                let state = self.around.sm.get(entity_id);
                self.set_alarm(state.as_ref());
            }
            _ => {}
        }
    }

    /// How long the template has to wait with its look at a change of `id`. One
    /// that names the entity has none; one that goes through all of a kind, or
    /// through everything, is asked once in [`PAUSE`], because everybody in the
    /// home waits for its answer.
    ///
    /// # Upstream: `homeassistant/helpers/template/render_info.py`, where one that
    ///   goes through everything has a pause of a minute
    fn is_too_soon(&self, id: &str) -> Duration {
        let memory = self.memory.lock();
        let is_named = memory.seen.names(id);
        let asked_at = memory.asked_at;
        drop(memory);
        let since = self.around.sm.clock().running().saturating_sub(asked_at);
        if is_named {
            Duration::ZERO
        } else {
            PAUSE.saturating_sub(since)
        }
    }

    /// Asks the template in `wait`, because of `event`, unless it is about to be
    /// asked already.
    fn ask_later(self: &Arc<Self>, wait: Duration, event: &Event) {
        let mut memory = self.memory.lock();
        if memory.is_over || memory.asks_later.is_some() {
            return;
        }
        let pause = self.around.sm.clock().sleep(wait);
        let (watch, event) = (Arc::downgrade(self), event.clone());
        let task = tokio::spawn(async move {
            pause.await;
            let Some(watch) = watch.upgrade() else { return };
            let sides = Sides::of(&event);
            let mut ask = || {
                watch.memory.lock().asks_later = None;
                watch.judged(Some((&event, &sides)), |memory| {
                    watch.judge_template(memory)
                });
            };
            watch.safely(|| watch.around.bus.in_turn(&mut ask));
        });
        memory.asks_later = Some(task.abort_handle());
        drop(memory);
    }

    /// Asks the template again whenever a new minute begins.
    fn ask_every_minute(self: &Arc<Self>) {
        let mut rings = self.rings.lock();
        if rings.is_some() {
            return;
        }
        let minute = Trigger::TimePattern {
            hours: None,
            minutes: None,
            seconds: Some("0".to_owned()),
        };
        let watch = Arc::downgrade(self);
        let ring = move || {
            if let Some(watch) = watch.upgrade() {
                let ask = || watch.judged(None, |memory| watch.judge_template(memory));
                watch.safely(|| watch.around.bus.in_turn(&mut { ask }));
            }
        };
        let alarm = minute.times().and_then(|times| {
            let times = times.ok_or_else(|| HassError::msg("a minute is a time"))?;
            self.around.sm.clock().alarm(times, ring)
        });
        match alarm {
            Ok(alarm) => *rings = Some(alarm),
            Err(error) => self.around.warn(&error),
        }
        drop(rings);
    }

    /// Goes by the time that the entity says now, or by none.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/time.py`
    ///   (`update_entity_trigger`)
    fn set_alarm(self: &Arc<Self>, state: Option<&State>) {
        let Eye::HourOf { offset, .. } = &self.eye else {
            return;
        };
        let clock = self.around.sm.clock();
        let offset = time::Duration::milliseconds(*offset);
        let said = state.and_then(|state| said_by(state, &self.around.sm));
        let every_day_at = |wall: time::Time| {
            let at = format!(
                "{:02}:{:02}:{:02}",
                wall.hour(),
                wall.minute(),
                wall.second()
            );
            let times = Trigger::Time { at }.times().ok().flatten();
            times.map(Moments::from)
        };
        let alarm = said.and_then(|said| {
            let (moments, day) = match said {
                Said::Daily(time) => (every_day_at(time + offset)?, None),
                Said::Once(moment) => {
                    // The alarm rings every day at that time, and only on the
                    // day itself it means something.
                    let shown = clock.show(moment.checked_add(offset)?);
                    (every_day_at(shown.time())?, Some(shown.date()))
                }
                Said::At(moment) => (Moments::Once(moment.checked_add(offset)?), None),
            };
            let watch = Arc::downgrade(self);
            let ring = move || {
                let Some(watch) = watch.upgrade() else { return };
                watch.safely(|| watch.around.bus.in_turn(&mut || watch.is_time(day)));
            };
            match clock.alarm(moments, ring) {
                Ok(alarm) => Some(alarm),
                Err(error) => {
                    self.around.warn(&error);
                    None
                }
            }
        });
        let before = std::mem::replace(&mut *self.rings.lock(), alarm);
        drop(before);
    }

    /// Says in the log that there is no answer, once until there is one again:
    /// a template is asked at every change in the home. Nobody looks for the
    /// reason why a rule does nothing that is turned off.
    fn tell(&self, memory: &mut Memory, error: &HassError) {
        if self.around.follower.is_on() && !std::mem::replace(&mut memory.is_told, true) {
            self.around.warn(error);
        }
    }

    /// `event` was fired.
    fn see(self: &Arc<Self>, event: &Event) {
        let is_of =
            |id: &String| event.data.get("entity_id").and_then(Json::as_str) == Some(id.as_str());
        match &self.eye {
            Eye::State {
                entity_id,
                attribute,
                from,
                to,
            } if is_of(entity_id) => {
                let sides = Sides::of(event);
                let attribute = attribute.as_deref();
                self.judged(Some((event, &sides)), |memory| {
                    judge_state(&sides, attribute, (from, to), memory)
                });
            }
            Eye::Number { entity_id, .. } if is_of(entity_id) => {
                let sides = Sides::of(event);
                self.judged(Some((event, &sides)), |memory| {
                    self.judge_number(sides.new.as_ref(), memory)
                });
            }
            Eye::Template(_) => {
                let id = event.data.get("entity_id").and_then(Json::as_str);
                let Some(id) = id.filter(|id| self.memory.lock().seen.has(id)) else {
                    return;
                };
                let wait = self.is_too_soon(id);
                if wait.is_zero() {
                    let sides = Sides::of(event);
                    self.judged(Some((event, &sides)), |memory| self.judge_template(memory));
                } else {
                    self.ask_later(wait, event);
                }
            }
            Eye::HourOf { entity_id, .. } if is_of(entity_id) => {
                let is_over = self.memory.lock().is_over;
                if !is_over {
                    self.set_alarm(Sides::of(event).new.as_ref());
                }
            }
            Eye::Event {
                event_type,
                data,
                context,
            } => {
                let is_it = event.event_type == *event_type
                    && !is_about_a_run(event, data.as_ref())
                    && data.as_ref().is_none_or(|data| fits(data, &event.data))
                    && context
                        .as_ref()
                        .is_none_or(|wanted| is_sent_by(wanted, &event.context));
                let verdict = Verdict {
                    ends: false,
                    fires: is_it,
                };
                self.judged(Some((event, &Sides::default())), |_| verdict);
            }
            Eye::Zone {
                entity_ids, zone, ..
            } => {
                let is_zone = event.data.get("zone").and_then(Json::as_str) == Some(zone);
                let verdict = Verdict {
                    ends: false,
                    fires: is_zone && entity_ids.iter().any(is_of),
                };
                let new = event.data.get("entity_id").and_then(Json::as_str);
                let sides = Sides {
                    old: None,
                    new: new.and_then(|id| self.around.sm.get(id)),
                };
                self.judged(Some((event, &sides)), |_| verdict);
            }
            Eye::Home { .. } => {
                let verdict = Verdict {
                    ends: false,
                    fires: true,
                };
                self.judged(Some((event, &Sides::default())), |_| verdict);
            }
            Eye::Entities {
                aim,
                entity_ids: Some(entity_ids),
                ..
            } if entity_ids.iter().any(is_of) => self.see_one_of(event, aim, entity_ids),
            Eye::Entities {
                aim,
                entity_ids: None,
                ..
            } => self.see_in_rooms(aim, event),
            _ => {}
        }
    }

    /// Does what the verdict of `judge` says: about an event with the two
    /// sides of a change, or about the time.
    fn judged(
        self: &Arc<Self>,
        event: Option<(&Event, &Sides)>,
        judge: impl FnOnce(&mut Memory) -> Verdict,
    ) {
        let mut memory = self.memory.lock();
        if memory.is_over {
            return;
        }
        let verdict = judge(&mut memory);
        let goes_by_time = memory.seen.time;
        if verdict.ends {
            memory.end_waits();
        }
        // The follower tells the home that it starts, and this hears of it too.
        drop(memory);
        if goes_by_time {
            self.ask_every_minute();
        }
        if !verdict.fires {
            return;
        }
        let (event, sides) = event.unzip();
        let mut said = self.said(event, sides);
        let Some(lasting) = &self.lasting else {
            self.fire(event.map(|event| event.context.clone()), said);
            return;
        };
        if !self.around.follower.is_on() {
            return;
        }
        let mut variables = self.around.variables.clone();
        variables.insert("trigger".to_owned(), said.clone().into_iter().collect());
        let period = match duration(lasting, &self.around.sm, &variables) {
            Ok(period) => period,
            Err(error) => {
                self.around.warn(&error);
                return;
            }
        };
        let span = time::Duration::try_from(period).unwrap_or_default();
        said.insert("for".to_owned(), Value::from_object(Span(span)));
        let context = event.map(|event| event.context.clone());
        if period.is_zero() {
            self.fire(context, said);
        } else {
            let mut memory = self.memory.lock();
            if !memory.is_over {
                let firing = Firing {
                    context,
                    variables: said,
                    is_calm: period >= CALM,
                };
                self.begin_wait(&mut memory, period, firing);
            }
            drop(memory);
        }
    }

    /// The clock shows the time of the trigger.
    fn is_time(&self, day: Option<time::Date>) {
        let is_over = self.memory.lock().is_over;
        let clock = self.around.sm.clock();
        let now = clock.now();
        let weekday = match &self.eye {
            Eye::HourOf { weekday, .. } => weekday.as_slice(),
            _ => &[],
        };
        let is_day = weekday.is_empty() || weekday.contains(&now.weekday().into());
        if is_over || !is_day || day.is_some_and(|day| day != now.date()) {
            return;
        }
        let mut said = self.introduction();
        let (platform, description) = match &self.eye {
            Eye::Pattern(_) => ("time_pattern", "time pattern".to_owned()),
            Eye::Hour {
                trigger: Trigger::Time { at },
                ..
            } if SunTime::from_text(at).is_some() => {
                let said = SunTime::from_text(at).map(|time| self.said_by_the_sun(time));
                self.fire(None, said.unwrap_or_default());
                return;
            }
            Eye::HourOf { entity_id, .. } => {
                said.insert("entity_id".to_owned(), Value::from(entity_id.clone()));
                ("time", format!("time set in {entity_id}"))
            }
            _ => {
                said.insert("entity_id".to_owned(), Value::from(()));
                ("time", "time".to_owned())
            }
        };
        said.insert("platform".to_owned(), Value::from(platform));
        said.insert("description".to_owned(), Value::from(description));
        let now = Stamp::at_home(to_the_second(now), clock);
        said.insert("now".to_owned(), Value::from_object(now));
        self.fire(None, said);
    }

    /// What `trigger` says when the sun rises or sets.
    ///
    /// # Upstream: `homeassistant/components/sun/trigger.py`
    fn said_by_the_sun(&self, time: SunTime) -> Variables {
        let mut said = self.introduction();
        let event = time.horizon.name();
        let has_offset = !time.offset.is_zero();
        let with = if has_offset { " with offset" } else { "" };
        said.extend([
            ("platform".to_owned(), Value::from("sun")),
            ("event".to_owned(), Value::from(event)),
            ("offset".to_owned(), Value::from_object(Span(time.offset))),
            (
                "description".to_owned(),
                Value::from(format!("{event}{with}")),
            ),
        ]);
        said
    }

    /// `id`, `idx` and `alias` of `trigger`.
    fn introduction(&self) -> Variables {
        let label = &self.label;
        Variables::from([
            ("id".to_owned(), Value::from(label.id.clone())),
            ("idx".to_owned(), Value::from(label.idx.to_string())),
            ("alias".to_owned(), Value::from(label.alias.clone())),
        ])
    }

    /// What `trigger` says about `event`.
    fn said(&self, event: Option<&Event>, sides: Option<&Sides>) -> Variables {
        let clock = self.around.sm.clock();
        let mut said = self.introduction();
        let mut say = |name: &str, value: Value| said.insert(name.to_owned(), value);
        let shown = |state: Option<&State>| {
            state.map_or_else(
                || Value::from(()),
                |state| states::shown(state.clone(), clock),
            )
        };
        let entity_id = event.and_then(|event| event.data.get("entity_id")?.as_str());
        let limit = |limit: &Option<Limit>| match limit {
            None => Value::from(()),
            Some(Limit::Number(number)) => Value::from(*number),
            Some(Limit::Entity(id)) => Value::from(id.clone()),
        };
        let id = entity_id.unwrap_or_default();
        let (platform, description) = match &self.eye {
            Eye::State { attribute, .. } => {
                say("attribute", Value::from(attribute.clone()));
                ("state", format!("state of {id}"))
            }
            Eye::Number { above, below, .. } => {
                say("above", limit(above));
                say("below", limit(below));
                ("numeric_state", format!("numeric state of {id}"))
            }
            Eye::Template(_) => {
                let description = entity_id.map_or_else(
                    || "time change or manual update via template".to_owned(),
                    |id| format!("{id} via template"),
                );
                ("template", description)
            }
            Eye::Event { .. } => {
                if let Some(event) = event {
                    say("event", shown_event(event, clock));
                }
                let name = event.map_or("", |event| event.event_type.as_str());
                say("platform", Value::from("event"));
                say("description", Value::from(format!("event '{name}'")));
                return said;
            }
            Eye::Zone { zone, is_left, .. } => {
                let event = if *is_left { "leave" } else { "enter" };
                let state = self.around.sm.get(zone);
                let name = state.as_ref().map_or_else(|| zone.clone(), State::name);
                let does = if *is_left { "leaving" } else { "entering" };
                say("event", Value::from(event));
                say("zone", shown(state.as_ref()));
                ("zone", format!("{id} {does} {name}"))
            }
            Eye::Home { is_stop } => {
                let (event, description) = if *is_stop {
                    ("shutdown", "Home Assistant stopping")
                } else {
                    ("start", "Home Assistant starting")
                };
                say("event", Value::from(event));
                say("platform", Value::from("homeassistant"));
                say("description", Value::from(description));
                return said;
            }
            Eye::Entities { name, .. } => (name.as_str(), format!("state of {id}")),
            Eye::Hour { .. } | Eye::HourOf { .. } | Eye::Pattern(_) | Eye::Calendar(_) => {
                return said;
            }
        };
        say("platform", Value::from(platform));
        say("description", Value::from(description));
        say("entity_id", Value::from(entity_id));
        say(
            "from_state",
            shown(sides.and_then(|sides| sides.old.as_ref())),
        );
        say(
            "to_state",
            shown(sides.and_then(|sides| sides.new.as_ref())),
        );
        say("for", Value::from(()));
        said
    }

    /// Starts the follower, with `trigger` and the variables of the trigger.
    fn fire(&self, context: Option<Context>, said: Variables) {
        self.fire_after(context, said, false);
    }

    /// The same, after a [wait](CALM) if it `is_calm`.
    fn fire_after(&self, context: Option<Context>, said: Variables, is_calm: bool) {
        let trigger: Value = said.into_iter().collect();
        let mut variables = Variables::from([("trigger".to_owned(), trigger)]);
        for (name, value) in &self.label.variables {
            let filled = template::filled_in(value, &self.around.sm, &variables);
            match filled {
                Ok(value) => {
                    variables.insert(name.clone(), Value::from_serialize(value));
                }
                Err(error) => {
                    self.around.warn(&error);
                    return;
                }
            }
        }
        let firing = Firing {
            context,
            variables,
            is_calm,
        };
        self.around.follower.clone().start(firing);
    }

    fn begin_wait(self: &Arc<Self>, memory: &mut Memory, length: Duration, firing: Firing) {
        let until = self.around.sm.clock().running().saturating_add(length);
        let waits = &mut memory.waits.next;
        // The lengths can differ, so the next one is not always the last.
        let place = waits.partition_point(|wait| wait.until <= until);
        let cause = Cause::now();
        waits.insert(
            place,
            Wait {
                until,
                firing,
                cause,
            },
        );
        if place == 0 {
            if let Some(timer) = memory.waits.timer.take() {
                timer.abort();
            }
            let timer = tokio::spawn(self.clone().keep_waiting(until));
            memory.waits.timer = Some(timer.abort_handle());
        }
    }

    /// The timer of the waits.
    async fn keep_waiting(self: Arc<Self>, mut until: Duration) {
        loop {
            self.around.sm.clock().sleep_until(until).await;
            let mut next = None;
            self.around.bus.in_turn(&mut || next = self.end_waits());
            match next {
                Some(next) => until = next,
                None => return,
            }
        }
    }

    /// Starts the follower for every wait whose time is up, and says until
    /// when to wait for the next.
    fn end_waits(&self) -> Option<Duration> {
        let now = self.around.sm.clock().running();
        loop {
            let mut memory = self.memory.lock();
            let until = memory.waits.next.front()?.until;
            if until > now {
                return Some(until);
            }
            let wait = memory.waits.next.pop_front();
            drop(memory);
            if let Some(Wait { firing, cause, .. }) = wait {
                let Firing {
                    context,
                    variables,
                    is_calm,
                } = firing;
                let fire = || self.fire_after(context, variables, is_calm);
                self.safely(|| cause.of(fire));
            }
        }
    }

    fn number_holds(&self, state: &State) -> HassResult<bool> {
        let Eye::Number {
            attribute,
            above,
            below,
            value_template,
            ..
        } = &self.eye
        else {
            return Ok(false);
        };
        let measure = Measure {
            attribute: attribute.as_deref(),
            above: above.as_ref(),
            below: below.as_ref(),
            value_template: value_template.as_deref(),
        };
        measure.holds(state, &self.around.sm, &self.around.variables)
    }

    /// A value that is not there or is no number is not inside the limits,
    /// and only a number outside of them arms the trigger.
    fn judge_number(&self, state: Option<&State>, memory: &mut Memory) -> Verdict {
        let Some(state) = state else {
            return Verdict::ENDS;
        };
        match self.number_holds(state) {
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
                Verdict::ENDS
            }
        }
    }

    /// Only an answer that is another one than the last counts. It ends what
    /// had to last even if both are a yes, and the trigger waits for a no
    /// then. An error is neither, and leaves everything as it is.
    fn judge_template(&self, memory: &mut Memory) -> Verdict {
        let Eye::Template(template) = &self.eye else {
            return Verdict::NOTHING;
        };
        let (answer, seen) = Seen::of(|| template.text(&self.around.variables));
        memory.asked_at = self.around.sm.clock().running();
        let answer = match answer {
            Ok(text) => {
                memory.seen = seen;
                Answer::Text(text)
            }
            Err(error) => {
                // What it would have looked at behind the error counts too.
                memory.seen.add(seen);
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

/// Whether `event` only says that a rule has begun or ended a run, or that it is
/// there or gone. A rule for every change at home means those of its devices,
/// and would hear of its own runs and of all other rules at every start. One that names the entity in `wanted`, the
/// data it asks for, hears of them.
fn is_about_a_run(event: &Event, wanted: Option<&Json>) -> bool {
    let id = event.data.get("entity_id").and_then(Json::as_str);
    let state = |side: &str| event.data.get(side)?.get("state")?.as_str();
    let (old, new) = (state("old_state"), state("new_state"));
    event.event_type == EVENT_STATE_CHANGED
        && id.is_some_and(|id| id.starts_with("automation."))
        && (old == new || old.is_none() || new.is_none())
        && wanted.is_none_or(|wanted| wanted.get("entity_id").is_none())
}

fn to_the_second(moment: OffsetDateTime) -> OffsetDateTime {
    moment.replace_nanosecond(0).unwrap_or(moment)
}

/// `event` for a template: `trigger.event.data.button`.
fn shown_event(event: &Event, clock: &Clock) -> Value {
    let origin = serde_json::to_value(event.origin).unwrap_or_default();
    let fields = [
        ("event_type", Value::from(event.event_type.clone())),
        ("data", Value::from_serialize(&event.data)),
        ("origin", Value::from_serialize(origin)),
        (
            "time_fired",
            Value::from_object(Stamp::utc(event.time_fired, clock)),
        ),
        ("context", states::context(&event.context)),
    ];
    fields.into_iter().collect()
}

/// Whether `context` is the one that is wanted: a value for each name, or a
/// list of which it is one.
fn is_sent_by(wanted: &Json, context: &Context) -> bool {
    let given = |name: &str| match name {
        "id" => Some(context.id.clone()),
        "parent_id" => context.parent_id.clone(),
        "user_id" => context.user_id.clone(),
        _ => None,
    };
    let Some(wanted) = wanted.as_object() else {
        return true;
    };
    wanted.iter().all(|(name, wanted)| {
        let given = given(name).map_or(Json::Null, Json::String);
        match wanted {
            Json::Array(several) => several.contains(&given),
            one => *one == given,
        }
    })
}

impl Side {
    fn has(&self, value: &Json) -> bool {
        match self {
            Self::Unsaid | Self::Any => true,
            Self::OneOf(states) => states.iter().any(|state| is_same(state, value)),
            Self::NoneOf(states) => !states.iter().any(|state| is_same(state, value)),
        }
    }
}

/// A state that is `to` has to stay that, and one that has left `from` must
/// not come back to it.
///
/// If neither is said every change counts, and each has its own time: a new
/// state ends that of the one before, a new attribute does not
/// (`state_automation_listener`, `triggers/state.py`).
fn judge_state(
    sides: &Sides,
    attribute: Option<&str>,
    (from, to): (&Side, &Side),
    memory: &mut Memory,
) -> Verdict {
    let value = |state: &Option<State>| {
        let value = state.as_ref().and_then(|state| value_of(state, attribute));
        value.unwrap_or_default()
    };
    let (old, new) = (value(&sides.old), value(&sides.new));
    let is_from = matches!(from, Side::Any | Side::OneOf(_)) && *to == Side::Unsaid;
    let is_there = sides.new.is_some();
    let lasts = is_there
        && memory.value.as_ref().is_some_and(|value| {
            // The value it had before it left, or the one it came to.
            is_same(value, &new) != is_from
        });
    let is_change = !is_same(&old, &new);
    let is_any = *from == Side::Unsaid && *to == Side::Unsaid;
    let counts = is_change || (is_any && attribute.is_none());
    let fires = counts && from.has(&old) && to.has(&new);
    if fires {
        memory.value = Some(if is_from { old } else { new });
    }
    Verdict {
        ends: !lasts,
        fires,
    }
}

/// Some entities of which one changes.
struct Entities<'e> {
    aim: &'e Aim,
    entity_ids: &'e [String],
    change: &'e Change,
    which: Which,
    sm: &'e StateMachine,
}

impl Entities<'_> {
    /// # Upstream: `homeassistant/helpers/trigger/entity_trigger.py::EntityTriggerBase`
    fn judge(&self, sides: &Sides) -> Verdict {
        let new = sides.new.as_ref();
        let is_valid = new.is_some_and(|state| self.is_valid(state));
        let (matches, all) = self.count();
        let lasts = match self.which {
            Which::Any => is_valid,
            Which::First => matches >= 1,
            Which::Last => all > 0 && matches == all,
        };
        let comes = sides
            .old
            .as_ref()
            .zip(new)
            .is_some_and(|(old, new)| is_valid && self.is_valid_change(old, new));
        let fires = comes
            && match self.which {
                Which::Any => true,
                Which::First => matches == 1,
                Which::Last => matches == all,
            };
        Verdict {
            ends: !lasts || fires,
            fires,
        }
    }

    fn is_valid(&self, state: &State) -> bool {
        let Some(kind) = kind_of(state, &self.aim.kinds) else {
            return false;
        };
        match self.change {
            Change::To(to) | Change::Between { to, .. } => has_one_of(state, kind, to),
            Change::From(from) => {
                is_there(state) && !has_one_of(state, kind, std::slice::from_ref(from))
            }
        }
    }

    fn is_valid_change(&self, old: &State, new: &State) -> bool {
        let Some(kind) = kind_of(old, &self.aim.kinds).or_else(|| kind_of(new, &self.aim.kinds))
        else {
            return false;
        };
        let value = |state: &State| value_of(state, kind.attribute.as_deref()).unwrap_or_default();
        let is_other = !is_same(&value(old), &value(new));
        match self.change {
            Change::To(to) => is_there(old) && is_other && !has_one_of(old, kind, to),
            Change::Between { from, .. } => {
                is_there(old) && is_other && has_one_of(old, kind, from)
            }
            Change::From(from) => is_other && has_one_of(old, kind, std::slice::from_ref(from)),
        }
    }

    /// How many of the entities are so, and how many say something.
    fn count(&self) -> (usize, usize) {
        let states = self.entity_ids.iter().filter_map(|id| self.sm.get(id));
        let there: Vec<State> = states
            .filter(|state| is_there(state) && kind_of(state, &self.aim.kinds).is_some())
            .collect();
        let matches = there.iter().filter(|state| self.is_valid(state)).count();
        (matches, there.len())
    }
}

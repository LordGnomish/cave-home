// SPDX-License-Identifier: Apache-2.0
//! Rules that start themselves by way of what they switch.
//!
//! Two rules make one lamp follow another, and two more the other way around.
//! Somebody presses twice, or the lamps begin in different states, and from
//! then on each answer of a lamp starts the next rule, for ever. In Home
//! Assistant, release 2026.5.2, nothing ends that.
//!
//! Here such a rule rests, for a second at first. Whoever turns a ring that a
//! rule turns back is in no circle, and has to find the home right soon after
//! the last step. Only a rule that goes on after thirty of these rests has one
//! of a minute from then on. What counts are starts by something that
//! was switched because of the rule itself, by it or by another that follows
//! it. A knob, a meter or a lamp that another rule switches start a rule as
//! often as they like, also while it rests. Each lamp counts by itself, and
//! what a lamp has said last while the rule did not listen starts it when the
//! rest is over, if the lamp is still so. If two lamps go together, the one that
//! has said something last does. The other one has another look ten seconds
//! later: if it is still so and nothing has come of the first, it counts.
//!
//! A rule that waits a second or more before it goes on, or whose trigger does,
//! is left alone: a lamp that shall blink does.
//!
//! The way back is known through lamps, groups, rooms, events and scripts, for
//! ten seconds each. It is not known through a scene, nor through something that
//! only follows a lamp, a light sensor say.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use minijinja::value::Value;
use parking_lot::Mutex;
use serde_json::{Map, Value as Json};

use super::cause::Cause;
use super::engine::EVENT_AUTOMATION_TRIGGERED;
use super::watch::Firing;
use crate::context::Context;
use crate::event_bus::EVENT_STATE_CHANGED;
use crate::state::StateMachine;
use crate::template::Variables;

/// So many starts of a rule by itself are a circle, each of them so long behind
/// the one before at most.
const MOST: usize = 20;
const SPAN: Duration = Duration::from_secs(10);
/// Whoever waits so long before he goes on is in no hurry, and wants a lamp to
/// blink, say. What follows is no circle.
pub const CALM: Duration = Duration::from_secs(1);
/// How long a rule rests then: so many times for a moment, and if it still goes
/// on, for a minute.
const PAUSE: Duration = Duration::from_secs(1);
const PAUSES: u32 = 30;
/// Somebody who moves a slider says something new again and again while the rule
/// rests, and a circle does not. A rest with so much news is a tenth of one.
const NEWS: usize = 2;
const TENTHS: u32 = 10;
const REST: Duration = Duration::from_secs(60);
/// The rests of the rules of a circle end one after the other, so that the
/// second finds what the first has done.
const APART: Duration = Duration::from_millis(500);

/// What only says something, and is not switched with the room it is in.
const SENSES: [&str; 18] = [
    "binary_sensor",
    "button",
    "calendar",
    "conversation",
    "date",
    "datetime",
    "device_tracker",
    "event",
    "image",
    "number",
    "person",
    "select",
    "sensor",
    "sun",
    "text",
    "time",
    "weather",
    "zone",
];

/// Something that a rule does and another hears of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum What {
    Entity(String),
    Event(String),
    /// What is done in a script, by the id of its context.
    Context(String),
}

impl What {
    fn name(&self) -> &str {
        let (Self::Entity(name) | Self::Event(name) | Self::Context(name)) = self;
        name
    }
}

/// What has led to something: rules, and the entities and events that have
/// started them.
#[derive(Debug, Clone, Default)]
pub struct Behind {
    pub rules: Cause,
    from: Cause,
    /// Those of the rules that wait for the end of it.
    waiting: Cause,
    /// One of the rules has [waited](CALM).
    is_calm: bool,
}

impl Behind {
    pub fn of_rules(rules: Cause) -> Self {
        Self {
            rules,
            ..Self::default()
        }
    }

    pub fn with(&self, others: &Self) -> Self {
        Self {
            rules: self.rules.with(&others.rules),
            from: self.from.with(&others.from),
            waiting: self.waiting.with(&others.waiting),
            is_calm: self.is_calm || others.is_calm,
        }
    }

    /// Whether the same rules and nothing else have led to both.
    fn is_same(&self, other: &Self) -> bool {
        (&self.rules, &self.from, self.is_calm) == (&other.rules, &other.from, other.is_calm)
    }

    /// The same after a [wait](CALM), if it `is_calm` or was before.
    pub fn after(&self, is_calm: bool) -> Self {
        Self {
            is_calm: is_calm || self.is_calm,
            ..self.clone()
        }
    }

    /// The same with `rule`, which `what` has started.
    pub fn and(&self, rule: &str, what: Option<&What>) -> Self {
        let from = what.map_or_else(|| self.from.clone(), |what| self.from.and(what.name()));
        Self {
            rules: self.rules.and(rule),
            from,
            waiting: self.waiting.clone(),
            is_calm: self.is_calm,
        }
    }

    /// The same for a run of `rule`. Those that have waited so far wait for that
    /// too, but only if somebody `waits` for the run.
    pub fn run_of(&self, rule: &str, waits: bool) -> Self {
        let others = if waits {
            self.waiting.clone()
        } else {
            Cause::default()
        };
        Self {
            waiting: others.and(rule),
            ..self.and(rule, None)
        }
    }

    /// Whether `rule` waits for the end of what this has led to.
    pub fn is_waited_for_by(&self, rule: &str) -> bool {
        self.waiting.has(rule)
    }
}

/// What rules have done, when, by how long the clock has been running, and what
/// has led to it.
#[derive(Default)]
pub struct Switched {
    done: Mutex<HashMap<What, Vec<(Duration, Behind)>>>,
    /// When something has last been held back, by the name of what it is.
    held_at: Mutex<HashMap<String, Duration>>,
    /// When the last of the rests ends.
    last_end: Mutex<Duration>,
}

impl Switched {
    /// `behind` has led to the call of an action of `domain` with `data`.
    pub fn note(
        &self,
        home: &StateMachine,
        (domain, data): (&str, &Map<String, Json>),
        context: &Context,
        behind: &Behind,
    ) {
        let ids = |name: &str| -> Vec<&str> {
            match data.get(name) {
                Some(Json::String(id)) => vec![id.as_str()],
                Some(Json::Array(ids)) => ids.iter().filter_map(Json::as_str).collect(),
                _ => Vec::new(),
            }
        };
        let mut entities = Vec::new();
        for id in ids("entity_id") {
            if id.eq_ignore_ascii_case("all") {
                entities.extend(home.entity_ids(Some(domain)));
            }
            entities.extend(members(home, id));
            entities.push(id.to_owned());
        }
        entities.extend(in_rooms(home, domain, &ids("area_id"), &ids("device_id")));
        let context = What::Context(context.id.clone());
        let all = entities.into_iter().map(What::Entity).chain([context]);
        self.add(home, all, behind);
    }

    /// `behind` has led to an event with `context`.
    pub fn note_event(&self, home: &StateMachine, context: &Context, behind: &Behind) {
        self.add(home, [What::Context(context.id.clone())], behind);
    }

    fn add(&self, home: &StateMachine, what: impl IntoIterator<Item = What>, behind: &Behind) {
        let now = home.clock().running();
        let mut done = self.done.lock();
        let is_lately = |at: Duration| now.saturating_sub(at) < SPAN;
        done.retain(|_, all| all.last().is_some_and(|(at, _)| is_lately(*at)));
        for what in what {
            let all = done.entry(what).or_default();
            // An answer can belong to any of the calls right before the last.
            all.retain(|(at, others)| now.saturating_sub(*at) < CALM && !others.is_same(behind));
            all.push((now, behind.clone()));
        }
        drop(done);
    }

    /// What has led to what is done with `context`.
    pub fn behind_context(&self, home: &StateMachine, context: &Context) -> Behind {
        let now = home.clock().running();
        let context = What::Context(context.id.clone());
        let found = self.done.lock().get(&context).cloned();
        let last = found.and_then(|mut all| all.pop());
        let lately = last.filter(|(at, _)| now.saturating_sub(*at) < SPAN);
        lately.map(|(_, behind)| behind).unwrap_or_default()
    }

    /// What has led to a start by `what`, in an event with `context`, without a
    /// wait in between.
    pub fn behind(&self, home: &StateMachine, what: &What, context: Option<&Context>) -> Behind {
        let behind = match (what, context) {
            (What::Entity(_), _) => self.behind_entity(home, what),
            // Others send events of the same name.
            (_, Some(context)) => self.behind_context(home, context),
            _ => Behind::default(),
        };
        if behind.is_calm {
            Behind::default()
        } else {
            behind
        }
    }

    /// What has lately led to something, or to a part of it.
    fn behind_entity(&self, home: &StateMachine, what: &What) -> Behind {
        let now = home.clock().running();
        let parts = match what {
            What::Entity(id) => members(home, id).into_iter().map(What::Entity).collect(),
            _ => Vec::new(),
        };
        let done = self.done.lock();
        let mut behind = Behind::default();
        for what in std::iter::once(what.clone()).chain(parts) {
            let all = done.get(&what).into_iter().flatten();
            let lately = all.filter(|(at, _)| now.saturating_sub(*at) < SPAN);
            for (_, others) in lately.filter(|(_, others)| !others.is_calm) {
                behind = behind.with(others);
            }
        }
        drop(done);
        behind
    }

    /// Something is held back now, and says when that is.
    fn hold(&self, home: &StateMachine, what: &What) -> Duration {
        let now = home.clock().running();
        let mut held_at = self.held_at.lock();
        held_at.retain(|_, at| now.saturating_sub(*at) < 3 * REST);
        held_at.insert(what.name().to_owned(), now);
        drop(held_at);
        now
    }

    /// Whether something else that has led to a start by `what` was held back
    /// itself later than that, and so says what is new.
    fn holds_newer(&self, what: &What, behind: &Behind, at: Duration) -> bool {
        let held_at = self.held_at.lock();
        let is_newer = |name: &str| {
            name != what.name() && held_at.get(name).is_some_and(|newest| *newest > at)
        };
        behind.from.any(is_newer)
    }

    /// When a rest that begins now is over, the last of so many `in_a_row`, in
    /// [tenths](TENTHS).
    fn end_of_rest(&self, now: Duration, in_a_row: u32) -> Duration {
        let rest = if in_a_row <= PAUSES * TENTHS {
            PAUSE
        } else {
            REST
        };
        let soonest = now.saturating_add(rest);
        let mut last = self.last_end.lock();
        let next = last.saturating_add(APART);
        // With very many of them some end together.
        let end = if next <= soonest.saturating_add(rest) {
            soonest.max(next)
        } else {
            soonest
        };
        *last = end;
        drop(last);
        end
    }
}

/// The lamps of a group and of the groups in it, none for anything else.
fn members(home: &StateMachine, id: &str) -> Vec<String> {
    let of_one = |id: &str| -> Vec<String> {
        let group = home.get(id);
        let ids = group.as_ref().and_then(|group| {
            let ids = group.attributes.get("entity_id")?.as_array()?;
            Some(ids.iter().filter_map(Json::as_str).map(str::to_owned))
        });
        ids.into_iter().flatten().collect()
    };
    let mut all = Vec::new();
    let mut seen = BTreeSet::from([id.to_owned()]);
    let mut left = of_one(id);
    while let Some(id) = left.pop() {
        if seen.insert(id.clone()) {
            left.extend(of_one(&id));
            all.push(id);
        }
    }
    all
}

/// What an action of `domain` switches in these rooms and of these devices.
fn in_rooms(home: &StateMachine, domain: &str, rooms: &[&str], devices: &[&str]) -> Vec<String> {
    let places = home.places();
    let Some(places) = places.filter(|_| !rooms.is_empty() || !devices.is_empty()) else {
        return Vec::new();
    };
    let is_one = |all: &[&str], id: &Option<String>| {
        id.as_ref().is_some_and(|id| all.contains(&id.as_str()))
    };
    let mut found = places.entities();
    found.retain(|entity| {
        let kind = entity
            .entity_id
            .split_once('.')
            .map_or("", |(kind, _)| kind);
        let is_switched = kind == domain || (domain == "homeassistant" && !SENSES.contains(&kind));
        let device = || places.device(entity.device_id.as_deref()?);
        is_switched
            && (is_one(devices, &entity.device_id)
                || is_one(rooms, &entity.area_id)
                || (entity.area_id.is_none()
                    && device().is_some_and(|device| is_one(rooms, &device.area_id))))
    });
    found.into_iter().map(|entity| entity.entity_id).collect()
}

/// A start that waits for the end of a rest.
pub struct Held {
    pub firing: Firing,
    /// What has led to it.
    pub behind: Behind,
    /// The same for the entities of rules.
    pub cause: Cause,
    /// When it was held back.
    at: Duration,
    /// When to look at it again, if something newer has had its turn first.
    later: Option<Duration>,
    /// How the entity was then.
    state: String,
}

/// The last starts of a rule by itself, for each thing that starts it.
#[derive(Default)]
pub struct Starts(Mutex<HashMap<What, Last>>);

#[derive(Default)]
struct Last {
    /// How many there were in a row, and when the last of them was.
    starts: usize,
    began: Duration,
    rests_until: Option<Duration>,
    held: Option<Held>,
    /// The rests in a row so far, in [tenths](TENTHS).
    rests: u32,
    /// How often something was held back in the last of them.
    news: usize,
    /// The log says already that this is a circle.
    is_told: bool,
}

impl Last {
    fn is_over(&self, now: Duration) -> bool {
        let is_old = self.starts == 0 || now.saturating_sub(self.began) >= SPAN;
        self.rests_until.is_none() && self.held.is_none() && is_old
    }
}

impl Starts {
    /// `what` starts the rule, by itself if `is_circle`. Whether the rule rests,
    /// and it is held back.
    pub fn is_resting(
        &self,
        home: &StateMachine,
        (what, is_circle): (&What, bool),
        (firing, behind): (&Firing, &Behind),
    ) -> bool {
        let now = home.clock().running();
        let mut all = self.0.lock();
        let Some(last) = all.get_mut(what) else {
            return false;
        };
        let is_resting = is_circle && last.rests_until.is_some_and(|until| now < until);
        // What starts the rule now is newer than what waits.
        last.news += usize::from(is_resting);
        last.held = if is_resting {
            held(home, what, firing, behind)
        } else {
            None
        };
        drop(all);
        is_resting
    }

    /// Counts a start of `rule` by itself. When its rest is over, if this is one
    /// too many and is held back.
    pub fn begin_rest(
        &self,
        rule: &str,
        home: &StateMachine,
        what: &What,
        (firing, behind): (&Firing, &Behind),
    ) -> Option<Duration> {
        let now = home.clock().running();
        let mut all = self.0.lock();
        all.retain(|_, last| !last.is_over(now));
        let last = all.entry(what.clone()).or_default();
        last.rests_until = None;
        if now.saturating_sub(last.began) >= SPAN {
            last.starts = 0;
        }
        last.starts += 1;
        last.began = now;
        if last.starts <= MOST {
            return None;
        }
        last.starts = 0;
        let rest = if last.news >= NEWS { 1 } else { TENTHS };
        last.rests = last.rests.saturating_add(rest);
        last.news = 0;
        let until = home.switched().end_of_rest(now, last.rests);
        last.rests_until = Some(until);
        last.held = held(home, what, firing, behind);
        let is_told = last.rests <= PAUSES * TENTHS || std::mem::replace(&mut last.is_told, true);
        drop(all);
        if !is_told {
            tracing::warn!(
                target: "cave_home_automation::engine",
                automation = %rule,
                by = %what.name(),
                "this automation starts itself again and again by what it switches; it does not \
                 listen to that for a minute — have it look first whether there is still \
                 something to do"
            );
        }
        Some(until)
    }

    /// The rest of the rule from `what` is over. What has waited for that, if it
    /// is still so.
    ///
    /// # Errors
    /// Something newer has its turn first. This is when to ask again.
    pub fn end_rest(&self, home: &StateMachine, what: &What) -> Result<Option<Held>, Duration> {
        let now = home.clock().running();
        let mut all = self.0.lock();
        let Some(last) = all.get_mut(what) else {
            return Ok(None);
        };
        let later = last.held.as_ref().and_then(|held| held.later);
        if last.rests_until.or(later).is_none_or(|until| until > now) {
            return Ok(None);
        }
        last.rests_until = None;
        let is_still_so = |held: &Held| match what {
            What::Entity(id) => home.is_state(id, &held.state),
            _ => false,
        };
        let mut held = last.held.take().filter(is_still_so);
        let is_older = |held: &mut Held| home.switched().holds_newer(what, &held.behind, held.at);
        if let Some(older) = held.take_if(is_older) {
            // The rule does not rest meanwhile, and what starts it takes the
            // place of this.
            let later = now.saturating_add(SPAN);
            last.held = Some(Held {
                at: now,
                later: Some(later),
                ..older
            });
            return Err(later);
        }
        if held.is_some() {
            // If it goes on in a circle, the next one is one too many.
            (last.starts, last.began) = (MOST, now);
        }
        drop(all);
        Ok(held)
    }

    /// Nothing waits any more.
    pub fn forget(&self) {
        for last in self.0.lock().values_mut() {
            last.held = None;
        }
    }
}

/// Only an entity can still be so later. An event is over.
fn held(home: &StateMachine, what: &What, firing: &Firing, behind: &Behind) -> Option<Held> {
    let What::Entity(id) = what else {
        return None;
    };
    Some(Held {
        firing: firing.clone(),
        behind: behind.clone(),
        cause: Cause::now(),
        state: home.get(id)?.state,
        at: home.switched().hold(home, what),
        later: None,
    })
}

/// What has started a rule, by what `variables` say about the trigger.
pub fn started_by(variables: &Variables) -> Option<What> {
    let text = |value: Value| value.as_str().map(str::to_owned);
    let trigger = variables.get("trigger")?;
    if let Some(id) = trigger.get_attr("entity_id").ok().and_then(text) {
        return Some(What::Entity(id));
    }
    let event = trigger.get_attr("event").ok()?;
    let name = text(event.get_attr("event_type").ok()?)?;
    if name == EVENT_STATE_CHANGED || name == EVENT_AUTOMATION_TRIGGERED {
        let data = event.get_attr("data").ok()?;
        return text(data.get_attr("entity_id").ok()?).map(What::Entity);
    }
    Some(What::Event(name))
}

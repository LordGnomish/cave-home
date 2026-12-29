// SPDX-License-Identifier: Apache-2.0
//! A rule at work: the one run it has at a time, how that begins and what ends
//! it.
//!
//! # Rules that follow each other
//!
//! The home is told when a rule begins ([`EVENT_AUTOMATION_TRIGGERED`]). Other
//! rules may follow it, others again those, and in the end this one. In Home
//! Assistant that comes to an end: one start is told in the middle of the
//! other, and so each rule finds at work all those that have led to it. Here
//! that is the same, and a long row of rules takes no more of the stack than
//! a short one. The first of them tells the home of all that begin because of
//! it, one after the other, and they take their first step when everybody has
//! been told.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context as Turn, Waker};
use std::time::Duration;

use futures::future::FutureExt;
use minijinja::value::Value as Jinja;
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use crate::automation::cause::Cause;
use crate::automation::checks::Moment;
use crate::automation::circles::{Behind, Starts, What, started_by};
use crate::automation::engine::{Automation, AutomationConfig, EVENT_AUTOMATION_TRIGGERED};
use crate::automation::plan::{Exceeded, Mode, Plan};
use crate::automation::watch::{Around, Attached, Firing, Follower};
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::{Event, EventOrigin};
use crate::script::ScriptContext;
use crate::script::run::{Run, asked};
use crate::template::{self, Stamp, Variables, states};

/// How a run has ended, for somebody who waits for that.
pub type Done = oneshot::Sender<HassResult<()>>;
type Tell = Option<Done>;

pub struct Rule {
    id: String,
    /// What a person calls it.
    name: String,
    plan: Plan,
    home: ScriptContext,
    /// The entity that stands for it, if the home names one.
    entity_id: Option<String>,
    /// As those who ask for it see it.
    automation: RwLock<Automation>,
    place: Mutex<Place>,
    /// In the mode `queued` one run at a time holds this.
    queue: tokio::sync::Mutex<()>,
    /// How often it has started itself lately.
    starts: Starts,
    /// What starts it, until it is taken away.
    triggers: Mutex<Vec<Attached>>,
}

/// The place for the runs, in the order in which they have begun.
#[derive(Default)]
struct Place {
    runs: Vec<AtWork>,
    /// The rule is taken away.
    is_gone: bool,
}

struct AtWork {
    /// `None` while the home is being told that it begins.
    task: Option<AbortHandle>,
    /// Tells the run that there is no step after the one it is at.
    is_over: Arc<AtomicBool>,
}

impl AtWork {
    fn end(self) {
        // Both, because a task goes on to the next moment in which it waits.
        self.is_over.store(true, Ordering::SeqCst);
        if let Some(task) = self.task {
            task.abort();
        }
    }
}

/// Why a rule does not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    /// It is at work, and does one thing at a time.
    Running,
    /// It is at work as often as it can be.
    Full,
    /// It is beginning, and has been told so itself.
    Beginning,
    /// It is turned off, or taken away.
    Off,
}

impl Follower for Rule {
    fn id(&self) -> &str {
        &self.id
    }

    /// A rule that is turned off watches as well: what changes in the
    /// meantime is no news when it is turned on again.
    fn is_on(&self) -> bool {
        self.automation.read().enabled
    }

    fn start(self: Arc<Self>, firing: Firing) {
        if !self.is_on() || Cause::now().has(&self.id) {
            return;
        }
        let sm = &self.home.sm;
        let by = started_by(&firing.variables);
        let mut behind = Behind::of_rules(Cause::now());
        if let Some(what) = by.as_ref().filter(|_| !firing.is_calm) {
            let context = firing.context.as_ref();
            behind = behind.with(&sm.switched().behind(sm, what, context));
        }
        let is_circle = behind.rules.has(&self.id);
        behind = behind.and(&self.id, by.as_ref());
        if let Some(what) = &by {
            let (what, start) = ((what, is_circle), (&firing, &behind));
            if self.starts.is_resting(sm, what, start) {
                return;
            }
        }
        self.start_by(by.filter(|_| is_circle), &firing, &behind);
    }
}

impl Rule {
    /// `behind` is what has led to this, and `circle` what has
    /// started the rule, if that comes from the rule itself.
    fn start_by(self: &Arc<Self>, circle: Option<What>, firing: &Firing, behind: &Behind) {
        let Some(variables) = self.variables(firing.variables.clone()) else {
            return;
        };
        if !self.is_met(&variables) {
            return;
        }
        if let Some(what) = circle {
            let (sm, start) = (&self.home.sm, (firing, behind));
            if let Some(until) = self.starts.begin_rest(&self.id, sm, &what, start) {
                self.rest(what, until);
                return;
            }
        }
        let context = following(firing.context.as_ref());
        match self.begin(context, variables, None, behind) {
            Err(No::Running) => {
                self.say_no("the automation is still running and is not started again");
            }
            Err(No::Full) => self.say_no("the automation is running as often as it can already"),
            Ok(()) | Err(No::Beginning | No::Off) => {}
        }
    }

    /// Has what `what` says last start the rule once its rest is over.
    fn rest(self: &Arc<Self>, what: What, until: Duration) {
        let Ok(home) = Handle::try_current() else {
            return;
        };
        let (rule, end) = (
            Arc::downgrade(self),
            self.home.sm.clock().sleep_until(until),
        );
        home.spawn(async move {
            end.await;
            let Some(rule) = rule.upgrade() else {
                return;
            };
            rule.home.bus.in_turn(&mut || {
                let held = match rule.starts.end_rest(&rule.home.sm, &what) {
                    Ok(held) => held,
                    Err(later) => return rule.rest(what.clone(), later),
                };
                if let Some(held) = held.filter(|_| rule.is_on()) {
                    let start = || rule.start_by(None, &held.firing, &held.behind);
                    held.cause.of(start);
                }
            });
        });
    }
}

/// A new context for what follows from that of `cause`.
///
/// # Upstream: `homeassistant/components/automation/entity.py::async_trigger`
fn following(cause: Option<&Context>) -> Context {
    Context::with_links(None, cause.map(|cause| cause.id.clone()))
}

impl Rule {
    pub fn new(
        config: AutomationConfig,
        entity_id: Option<String>,
        home: ScriptContext,
    ) -> Arc<Self> {
        let plan = config.plan.clone().map_or_else(
            || Plan::of_lists(&config.triggers, &config.conditions, &config.actions),
            |plan| *plan,
        );
        Arc::new(Self {
            id: config.id.clone(),
            name: config.alias.clone().unwrap_or_else(|| config.id.clone()),
            plan,
            home,
            entity_id,
            automation: RwLock::new(Automation {
                enabled: config.enabled,
                config,
                last_triggered: None,
                run_count: 0,
                error_count: 0,
            }),
            place: Mutex::default(),
            queue: tokio::sync::Mutex::default(),
            starts: Starts::default(),
            triggers: Mutex::default(),
        })
    }

    /// Has its triggers start the rule from now on.
    pub fn follow(self: &Arc<Self>) -> HassResult<()> {
        let mut variables = Variables::new();
        variables.insert("this".to_owned(), self.this());
        let sm = &self.home.sm;
        let ask = |value: &Value, known: &Variables| template::filled_in_before(value, sm, known);
        let around = Around {
            sm: sm.clone(),
            bus: self.home.bus.clone(),
            follower: self.clone(),
            variables: asked(&self.plan.trigger_variables, variables, ask)?,
        };
        for trigger in &self.plan.triggers {
            let trigger = Attached::new(trigger, &around)?;
            self.triggers.lock().push(trigger);
        }
        Ok(())
    }

    pub fn automation(&self) -> Automation {
        self.automation.read().clone()
    }

    /// The state of the entity that stands for the rule, as it is now.
    fn this(&self) -> Jinja {
        let state = self.entity_id.as_ref().and_then(|id| self.home.sm.get(id));
        state.map_or_else(
            || Jinja::from(()),
            |state| states::as_dict(&state, self.home.sm.clock()),
        )
    }

    /// What the conditions and the steps know: what has started the rule, and
    /// its own variables. `None` if one of them has no answer.
    pub fn variables(&self, mut started: Variables) -> Option<Variables> {
        started.insert("this".to_owned(), self.this());
        let Plan {
            variables,
            trigger_variables,
            ..
        } = &self.plan;
        // One that both have is that of the rule.
        let mut named = trigger_variables.clone();
        for (name, value) in variables {
            match named.iter_mut().find(|(known, _)| known == name) {
                Some((_, known)) => known.clone_from(value),
                None => named.push((name.clone(), value.clone())),
            }
        }
        let ask =
            |value: &Value, known: &Variables| template::filled_in(value, &self.home.sm, known);
        match asked(&named, started, ask) {
            Ok(variables) => Some(variables),
            Err(error) => {
                tracing::error!(
                    target: "cave_home_automation::engine",
                    automation = %self.id,
                    %error,
                    "a variable has no answer, and the automation is not started — look at its \
                     `variables`"
                );
                None
            }
        }
    }

    pub fn is_met(&self, variables: &Variables) -> bool {
        Moment::new(&self.home.sm, variables).meets(&self.plan.conditions) == Some(true)
    }

    fn say_no(&self, why: &str) {
        macro_rules! say {
            ($level:ident) => {
                tracing::$level!(
                    target: "cave_home_automation::engine",
                    automation = %self.id,
                    "{why}"
                )
            };
        }
        match self.plan.max_exceeded {
            Exceeded::Silent => {}
            Exceeded::Debug => say!(debug),
            Exceeded::Info => say!(info),
            Exceeded::Warning => say!(warn),
            Exceeded::Error => say!(error),
        }
    }

    /// Whether a run that somebody waits for would wait for that one itself, or
    /// end it: it is `behind` that, and has not ended. A rule that has only
    /// switched what has led to this waits for nobody.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::Script._async_run` (the
    ///   recursion that is not allowed)
    pub fn is_behind_itself(&self, behind: &Behind) -> bool {
        matches!(self.plan.mode, Mode::Restart | Mode::Queued) && behind.is_waited_for_by(&self.id)
    }

    /// Begins a run, for somebody who waits until it is `done` also if the rule
    /// is turned off. `behind` is what has led to it.
    pub fn begin(
        self: &Arc<Self>,
        context: Context,
        variables: Variables,
        done: Option<Done>,
        behind: &Behind,
    ) -> Result<(), No> {
        let is_waited_for = done.is_some();
        let is_over = self.take_place(is_waited_for)?;
        let beginner = Beginner {
            rule: self.clone(),
            context,
            variables,
            is_over,
            done,
            cause: Cause::now().and(&self.id),
            behind: behind.run_of(&self.id, is_waited_for),
        };
        beginner.begin();
        Ok(())
    }

    /// Has the rule count as running from now on.
    fn take_place(&self, by_hand: bool) -> Result<Arc<AtomicBool>, No> {
        let mut place = self.place.lock();
        // Whoever turns the rule off or takes it away says so first and then
        // ends what he finds here. So this sees the one, or that finds this.
        if place.is_gone || !(by_hand || self.is_on()) {
            return Err(No::Off);
        }
        let is_at_work = |run: &AtWork| run.task.as_ref().is_none_or(|task| !task.is_finished());
        place.runs.retain(is_at_work);
        if place.runs.iter().any(|run| run.task.is_none()) {
            return Err(No::Beginning);
        }
        let ended = match self.plan.mode {
            Mode::Single if !place.runs.is_empty() => return Err(No::Running),
            Mode::Queued | Mode::Parallel if place.runs.len() >= self.plan.most() => {
                return Err(No::Full);
            }
            Mode::Restart => std::mem::take(&mut place.runs),
            _ => Vec::new(),
        };
        let is_over = Arc::<AtomicBool>::default();
        place.runs.push(AtWork {
            task: None,
            is_over: is_over.clone(),
        });
        drop(place);
        ended.into_iter().for_each(AtWork::end);
        Ok(is_over)
    }

    /// The run, from its first step to its last.
    async fn run(self: Arc<Self>, run: Run, variables: Variables, (cause, tell): (Cause, Tell)) {
        let turn = match self.plan.mode {
            Mode::Queued => Some(self.queue.lock().await),
            _ => None,
        };
        let steps = AssertUnwindSafe(run.to_the_end(&self.plan.steps, variables));
        let wrong = |_| Err(HassError::msg("something has gone wrong in a step"));
        let done = steps.catch_unwind().await.unwrap_or_else(wrong);
        drop(turn);
        let is_it = |at_work: &AtWork| Arc::ptr_eq(&at_work.is_over, &run.is_over);
        self.place.lock().runs.retain(|at_work| !is_it(at_work));
        let mut automation = self.automation.write();
        match &done {
            Ok(()) => automation.run_count += 1,
            Err(error) => {
                tracing::error!(
                    target: "cave_home_automation::engine",
                    automation = %self.id,
                    %error,
                    "a step of the automation has failed, and what comes after it is left out — \
                     look at \
                     that step"
                );
                automation.error_count += 1;
            }
        }
        drop(automation);
        let rule = self.clone();
        let end = move || {
            cause.of(|| rule.show());
            if let Some(tell) = tell {
                // It is no matter if nobody waits any more.
                let _ = tell.send(done);
            }
        };
        // Whoever has started the run is still telling the home something. The
        // end of the run is news of its own, and has its turn after that.
        match Handle::try_current() {
            Ok(home) if run.is_ahead.load(Ordering::SeqCst) => {
                home.spawn(async move { end() });
            }
            _ => end(),
        }
    }

    /// Has the entity that stands for the rule say how it is.
    ///
    /// # Upstream: `homeassistant/components/automation/entity.py::AutomationEntity`
    pub fn show(&self) {
        let Some(entity_id) = &self.entity_id else {
            return;
        };
        // In its turn, so that nothing changes between the look at the rule and
        // the moment in which that is written down.
        self.home.bus.in_turn(&mut || {
            let Some((state, attributes)) = self.looks() else {
                return;
            };
            let sm = &self.home.sm;
            let shown = sm.async_set_internal(entity_id, state.to_owned(), attributes, false, None);
            if let Err(error) = shown {
                tracing::error!(
                    target: "cave_home_automation::engine",
                    automation = %self.id,
                    %error,
                    "the automation works and cannot be shown — start your home again, and update \
                     it if that does not help"
                );
            }
        });
    }

    /// The state and the attributes of its entity, `None` once it is taken
    /// away.
    fn looks(&self) -> Option<(&'static str, BTreeMap<String, Value>)> {
        let (is_gone, current) = {
            let place = self.place.lock();
            (place.is_gone, place.runs.len())
        };
        if is_gone {
            return None;
        }
        let clock = self.home.sm.clock();
        let (is_on, last_triggered) = {
            let automation = self.automation.read();
            (automation.enabled, automation.last_triggered)
        };
        let last_triggered = last_triggered.map(|at| Stamp::utc(at, clock).iso("T"));
        let mut attributes = BTreeMap::from([
            ("id".to_owned(), json!(self.id)),
            ("friendly_name".to_owned(), json!(self.name)),
            ("last_triggered".to_owned(), json!(last_triggered)),
            ("mode".to_owned(), json!(self.plan.mode.word())),
            ("current".to_owned(), json!(current)),
        ]);
        if matches!(self.plan.mode, Mode::Queued | Mode::Parallel) {
            attributes.insert("max".to_owned(), json!(self.plan.most()));
        }
        Some((if is_on { "on" } else { "off" }, attributes))
    }

    pub fn turn_on(&self) {
        self.automation.write().enabled = true;
        self.show();
    }

    /// Has its triggers start nothing any more. They go on watching. What the
    /// rule is doing ends, unless it `goes_on` with that.
    pub fn turn_off(&self, goes_on: bool) {
        self.automation.write().enabled = false;
        self.starts.forget();
        for trigger in self.triggers.lock().iter() {
            trigger.stop_waiting();
        }
        if !goes_on {
            self.end_runs();
        }
        self.show();
    }

    /// Takes the rule away, with its triggers and what it is doing.
    pub fn retire(&self) {
        self.place.lock().is_gone = true;
        let triggers = std::mem::take(&mut *self.triggers.lock());
        drop(triggers);
        self.end_runs();
    }

    pub fn entity_id(&self) -> Option<&str> {
        self.entity_id.as_deref()
    }

    pub fn is_at_work(&self) -> bool {
        let place = self.place.lock();
        place
            .runs
            .iter()
            .any(|run| run.task.as_ref().is_none_or(|task| !task.is_finished()))
    }

    /// Ends the runs, if there are any. The rule is free for the next at once.
    pub fn end_runs(&self) {
        let runs = std::mem::take(&mut self.place.lock().runs);
        runs.into_iter().for_each(AtWork::end);
    }
}

/// A rule that has taken its place and not yet its first step.
struct Beginner {
    rule: Arc<Rule>,
    context: Context,
    variables: Variables,
    is_over: Arc<AtomicBool>,
    done: Option<Done>,
    /// The rules that have led to this run, itself included: for the entities
    /// of rules, and for what the run switches.
    cause: Cause,
    behind: Behind,
}

thread_local! {
    /// Those that begin on this thread at the moment: one, and all that begin
    /// because of it.
    static BEGINNERS: RefCell<Option<Vec<Beginner>>> = const { RefCell::new(None) };
}

impl Beginner {
    fn begin(self) {
        let is_first = BEGINNERS.with_borrow_mut(|all| {
            let is_first = all.is_none();
            all.get_or_insert_default().push(self);
            is_first
        });
        if !is_first {
            // The first one is in the middle of telling the home.
            return;
        }
        let row = Row;
        for number in 0.. {
            let news = |all: &Option<Vec<Self>>| Some(all.as_ref()?.get(number)?.news());
            let Some((rule, cause, event)) = BEGINNERS.with_borrow(news) else {
                break;
            };
            cause.of(|| {
                rule.home.bus.fire(event);
                rule.automation.write().last_triggered = Some(rule.home.sm.clock().utc_now());
                rule.show();
            });
        }
        row.end().into_iter().for_each(Self::go);
    }

    fn news(&self) -> (Arc<Rule>, Cause, Event) {
        let rule = &self.rule;
        let mut data = json!({ "name": rule.name });
        if let Some(entity_id) = &rule.entity_id {
            data["entity_id"] = json!(entity_id);
        }
        let trigger = self.variables.get("trigger");
        let source = trigger.and_then(|trigger| trigger.get_attr("description").ok());
        if let Some(source) = source.as_ref().and_then(Jinja::as_str) {
            data["source"] = json!(source);
        }
        data["item_id"] = json!(rule.id);
        // In a home that only watches, nobody should take this run for
        // something that has happened.
        if rule.home.services.only_watching() {
            data["only_watched"] = json!(true);
        }
        let event = Event::new(
            EVENT_AUTOMATION_TRIGGERED.to_owned(),
            data,
            EventOrigin::Local,
            self.context.clone(),
        );
        (rule.clone(), self.cause.clone(), event)
    }

    /// Goes as far as the first step that takes time, and leaves the rest to a
    /// task, unless somebody who was told has ended the run.
    fn go(mut self) {
        if self.my(&mut self.rule.place.lock()).is_none() {
            return;
        }
        let rule = &self.rule;
        let mut run = Run::new(rule.home.clone(), self.context.clone(), &rule.id);
        run.is_over = self.is_over.clone();
        run.behind = self.behind.clone();
        let is_ahead = run.is_ahead.clone();
        is_ahead.store(true, Ordering::SeqCst);
        let variables = std::mem::take(&mut self.variables);
        let tell = (self.cause.clone(), self.done.take());
        let mut steps = rule.clone().run(run, variables, tell).boxed();
        let is_done = steps
            .as_mut()
            .poll_unpin(&mut Turn::from_waker(Waker::noop()))
            .is_ready();
        is_ahead.store(false, Ordering::SeqCst);
        if is_done {
            return;
        }
        let mut place = self.rule.place.lock();
        if let Some(at_work) = self.my(&mut place) {
            at_work.task = Some(tokio::spawn(steps).abort_handle());
        }
        drop(place);
    }

    /// The run it has taken the place for, if that is still there.
    fn my<'p>(&self, place: &'p mut Place) -> Option<&'p mut AtWork> {
        let mut runs = place.runs.iter_mut();
        runs.find(|run| Arc::ptr_eq(&run.is_over, &self.is_over))
    }
}

/// Whoever does not get as far as the first step, because a listener has
/// panicked say, leaves the place.
impl Drop for Beginner {
    fn drop(&mut self) {
        let mut place = self.rule.place.lock();
        if self.my(&mut place).is_some_and(|run| run.task.is_none()) {
            place
                .runs
                .retain(|run| !Arc::ptr_eq(&run.is_over, &self.is_over));
        }
    }
}

/// The row of beginners of this thread, until this is dropped.
struct Row;

impl Row {
    fn end(self) -> Vec<Beginner> {
        let all = BEGINNERS.take();
        drop(self);
        all.unwrap_or_default()
    }
}

impl Drop for Row {
    fn drop(&mut self) {
        let all = BEGINNERS.take();
        drop(all);
    }
}

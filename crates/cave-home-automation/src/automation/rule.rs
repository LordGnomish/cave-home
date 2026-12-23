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
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use crate::automation::conditions::{Condition, all_met};
use crate::automation::engine::{Automation, AutomationConfig, EVENT_AUTOMATION_TRIGGERED};
use crate::automation::triggers::Trigger;
use crate::automation::watch::{Attached, Follower};
use crate::context::Context;
use crate::error::HassResult;
use crate::event_bus::{Event, EventBus, EventOrigin};
use crate::script::{Ahead, Script, ScriptContext};

/// How a run has ended, for somebody who waits for that.
pub type Done = oneshot::Sender<HassResult<()>>;

pub struct Rule {
    id: String,
    conditions: Vec<Condition>,
    script: Script,
    home: ScriptContext,
    /// The data of [`EVENT_AUTOMATION_TRIGGERED`].
    introduction: Value,
    /// As those who ask for it see it.
    automation: RwLock<Automation>,
    place: Mutex<Place>,
    /// What starts it, until it is taken away.
    triggers: Mutex<Vec<Attached>>,
}

/// The place for the one run.
#[derive(Default)]
struct Place {
    /// One that has come to its end stays here until the next.
    run: Option<Run>,
    /// The rule is taken away.
    is_gone: bool,
}

struct Run {
    /// `None` while the home is being told that it begins.
    task: Option<AbortHandle>,
    /// Tells the run that there is no step after the one it is at.
    is_over: Arc<AtomicBool>,
}

impl Run {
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
    /// It is at work.
    Running,
    /// It is beginning, and has been told so itself.
    Beginning,
    /// It is turned off, or taken away.
    Off,
}

impl Follower for Rule {
    fn name(&self) -> &str {
        &self.id
    }

    /// A rule that is turned off watches as well: what changes in the
    /// meantime is no news when it is turned on again.
    fn is_on(&self) -> bool {
        self.automation.read().enabled
    }

    fn start(self: Arc<Self>, context: Context) {
        if !self.is_on() || !self.is_met() {
            return;
        }
        if self.begin(context, None) == Err(No::Running) {
            tracing::warn!(
                target: "cave_home_automation::engine",
                automation = %self.id,
                "the automation is still running and is not started again"
            );
        }
    }
}

impl Rule {
    pub fn new(config: AutomationConfig, introduction: Value, home: ScriptContext) -> Arc<Self> {
        Arc::new(Self {
            id: config.id.clone(),
            conditions: config.conditions.clone(),
            script: Script::new(config.id.clone(), config.actions.clone()),
            home,
            introduction,
            automation: RwLock::new(Automation {
                enabled: config.enabled,
                config,
                last_triggered: None,
                run_count: 0,
                error_count: 0,
            }),
            place: Mutex::default(),
            triggers: Mutex::default(),
        })
    }

    /// Lets `trigger` start the rule from now on.
    pub fn follow(self: &Arc<Self>, trigger: &Trigger) -> HassResult<()> {
        let trigger = Attached::new(trigger, &self.home.sm, &self.home.bus, self.clone())?;
        self.triggers.lock().push(trigger);
        Ok(())
    }

    pub fn automation(&self) -> Automation {
        self.automation.read().clone()
    }

    pub fn is_met(&self) -> bool {
        all_met(&self.conditions, &self.home.sm)
    }

    /// Begins a run, for somebody who waits until it is `done` also if the rule
    /// is turned off.
    pub fn begin(self: &Arc<Self>, context: Context, done: Option<Done>) -> Result<(), No> {
        let is_over = self.take_place(done.is_some())?;
        let beginner = Beginner {
            rule: self.clone(),
            context,
            is_over,
            done,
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
        match place.run.as_ref().map(|run| run.task.as_ref()) {
            Some(None) => return Err(No::Beginning),
            Some(Some(task)) if !task.is_finished() => return Err(No::Running),
            _ => {}
        }
        let is_over = Arc::<AtomicBool>::default();
        place.run = Some(Run {
            task: None,
            is_over: is_over.clone(),
        });
        drop(place);
        Ok(is_over)
    }

    /// The run, from its first step to its last.
    async fn run(
        self: Arc<Self>,
        context: Context,
        ahead: Ahead,
        is_over: Arc<AtomicBool>,
        tell: Option<Done>,
    ) {
        let run = self.script.run_until(&self.home, &context, ahead, is_over);
        let done = run.await;
        let mut automation = self.automation.write();
        match &done {
            Ok(()) => {
                automation.run_count += 1;
                automation.last_triggered = Some(self.home.sm.clock().utc_now());
            }
            Err(error) => {
                tracing::error!(
                    target: "cave_home_automation::engine",
                    automation = %self.id,
                    %error,
                    "automation actions failed"
                );
                automation.error_count += 1;
            }
        }
        drop(automation);
        if let Some(tell) = tell {
            // It is no matter if nobody waits any more.
            let _ = tell.send(done);
        }
    }

    pub fn turn_on(&self) {
        self.automation.write().enabled = true;
    }

    /// Ends what the rule is doing. Its triggers go on watching, and start
    /// nothing.
    pub fn turn_off(&self) {
        self.automation.write().enabled = false;
        for trigger in self.triggers.lock().iter() {
            trigger.stop_waiting();
        }
        self.end_run();
    }

    /// Takes the rule away, with its triggers and what it is doing.
    pub fn retire(&self) {
        self.place.lock().is_gone = true;
        let triggers = std::mem::take(&mut *self.triggers.lock());
        drop(triggers);
        self.end_run();
    }

    /// Ends the run, if there is one. The rule is free for the next at once.
    fn end_run(&self) {
        let run = self.place.lock().run.take();
        if let Some(run) = run {
            run.end();
        }
    }
}

/// A rule that has taken its place and not yet its first step.
struct Beginner {
    rule: Arc<Rule>,
    context: Context,
    is_over: Arc<AtomicBool>,
    done: Option<Done>,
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
            let Some((bus, event)) = BEGINNERS.with_borrow(news) else {
                break;
            };
            bus.fire(event);
        }
        row.end().into_iter().for_each(Self::go);
    }

    fn news(&self) -> (Arc<dyn EventBus>, Event) {
        let event = Event::new(
            EVENT_AUTOMATION_TRIGGERED.to_owned(),
            self.rule.introduction.clone(),
            EventOrigin::Local,
            self.context.clone(),
        );
        (self.rule.home.bus.clone(), event)
    }

    /// Takes the first step, unless somebody who was told has ended the run.
    fn go(mut self) {
        let done = self.done.take();
        let mut place = self.rule.place.lock();
        if let Some(run) = self.my(&mut place) {
            let ahead = self.rule.script.begin(&self.rule.home);
            let (rule, context) = (self.rule.clone(), self.context.clone());
            let steps = rule.run(context, ahead, self.is_over.clone(), done);
            run.task = Some(tokio::spawn(steps).abort_handle());
        }
        drop(place);
    }

    /// The run it has taken the place for, if that is still there.
    fn my<'p>(&self, place: &'p mut Place) -> Option<&'p mut Run> {
        let run = place.run.as_mut()?;
        Arc::ptr_eq(&run.is_over, &self.is_over).then_some(run)
    }
}

/// Whoever does not get as far as the first step, because a listener has
/// panicked say, leaves the place.
impl Drop for Beginner {
    fn drop(&mut self) {
        let mut place = self.rule.place.lock();
        if self.my(&mut place).is_some_and(|run| run.task.is_none()) {
            place.run = None;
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

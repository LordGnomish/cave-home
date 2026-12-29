// SPDX-License-Identifier: Apache-2.0
//! A run: the steps of a rule from the first to the last, with its variables.
//!
//! # The first turn
//!
//! The task of a run has to wait for its turn, and in the meantime a button
//! that was pressed can be let go. A rule that waits for this in its first
//! step must not miss it. So whoever starts a run lets it go
//! [ahead](Run::is_ahead) at once: through variables, conditions and blocks up
//! to the first step that takes time or reaches out of the rule. The task
//! goes on from there.
//!
//! # Upstream: `homeassistant/helpers/script.py::_ScriptRun`

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt, join_all};
use minijinja::value::Value;
use parking_lot::Mutex;
use serde_json::{Map, Value as Json, json};
use tokio::sync::oneshot;

use super::ScriptContext;
use super::scope::Scope;
use crate::automation::checks::{Moment, duration, is_step_enabled, is_true};
use crate::automation::circles::{Behind, CALM};
use crate::automation::plan::{
    Check, Length, Named, PlannedTrigger, Rounds, Step, StepKind, Watched,
};
use crate::automation::watch::{Around, Attached, Firing, Follower};
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::EventOrigin;
use crate::state::valid_entity_id;
use crate::template::{self, Template, Variables, value};

/// How often `while` and `until` go around before the log says so, and before
/// that is the end (`REPEAT_WARN_ITERATIONS`, `REPEAT_TERMINATE_ITERATIONS`).
const MANY_ROUNDS: usize = 5_000;
const MOST_ROUNDS: usize = 10_000;

/// Why there is no next step.
pub enum Halt {
    /// A condition of this block is not met. The blocks around it go on.
    NotMet,
    /// A step says that it is enough.
    Stop,
    /// It cannot go on: the time of a wait is up, say.
    Abort(String),
    /// A step has failed.
    Failed(HassError),
}

impl From<HassError> for Halt {
    fn from(error: HassError) -> Self {
        Self::Failed(error)
    }
}

impl Halt {
    /// Whether a step that says so can be left behind (`continue_on_error`).
    /// A mistake in the rule cannot: it would fail each time.
    const fn is_passing(&self) -> bool {
        matches!(self, Self::Failed(HassError::Other(_)))
    }
}

pub struct Run {
    home: ScriptContext,
    context: Context,
    /// That of the rule, for the log.
    name: String,
    /// Set by whoever ends the run: there is no step after the one it is at.
    pub is_over: Arc<AtomicBool>,
    /// It does not have its own turn yet, and does nothing that is heard of
    /// outside.
    pub is_ahead: Arc<AtomicBool>,
    /// What has led to it, its own rule included.
    pub behind: Behind,
    /// It has [waited](CALM) for something.
    is_calm: AtomicBool,
}

impl Run {
    pub fn new(home: ScriptContext, context: Context, name: &str) -> Self {
        Self {
            home,
            context,
            name: name.to_owned(),
            is_over: Arc::default(),
            is_ahead: Arc::default(),
            behind: Behind::default(),
            is_calm: AtomicBool::new(false),
        }
    }

    /// Does `steps`, beginning with `variables`. Once it is over this does not
    /// return any more: whoever has ended it drops it.
    pub async fn to_the_end(&self, steps: &[Step], variables: Variables) -> HassResult<()> {
        let scope = Scope::of_run(variables);
        scope.define("context", template::states::context(&self.context));
        match self.steps(steps, scope).await {
            Ok(()) | Err(Halt::NotMet | Halt::Stop) => Ok(()),
            Err(Halt::Abort(why)) => Err(HassError::msg(why)),
            Err(Halt::Failed(error)) => Err(error),
        }
    }

    /// The steps of a block, one after the other.
    fn steps<'r>(&'r self, steps: &'r [Step], scope: Scope) -> BoxFuture<'r, Result<(), Halt>> {
        async move {
            for step in steps {
                if self.is_over.load(Ordering::SeqCst) {
                    return std::future::pending().await;
                }
                let began = self.home.sm.clock().running();
                let done = self.step(step, &scope).await;
                let is_wait = matches!(
                    step.kind,
                    StepKind::Delay(_)
                        | StepKind::WaitTemplate { .. }
                        | StepKind::WaitForTrigger { .. }
                );
                if is_wait && self.home.sm.clock().running().saturating_sub(began) >= CALM {
                    self.is_calm.store(true, Ordering::SeqCst);
                }
                match done {
                    Err(Halt::NotMet) => break,
                    Err(halt) if step.goes_on && halt.is_passing() => {
                        if let Halt::Failed(error) = halt {
                            tracing::warn!(
                                target: "cave_home_automation::script",
                                automation = %self.name,
                                %error,
                                "a step has failed, and the rule goes on as it should — look at \
                                 that step"
                            );
                        }
                    }
                    done => done?,
                }
            }
            Ok(())
        }
        .boxed()
    }

    /// What has led to what it does now.
    fn behind_now(&self) -> Behind {
        self.behind.after(self.is_calm.load(Ordering::SeqCst))
    }

    /// Waits for the turn of the task, if it has not come yet.
    async fn turn(&self) {
        if self.is_ahead.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    }

    async fn step(&self, step: &Step, scope: &Scope) -> Result<(), Halt> {
        if let Some(enabled) = &step.enabled {
            if !is_step_enabled(enabled, &self.home.sm, &scope.all())? {
                return Ok(());
            }
        }
        match &step.kind {
            StepKind::Call {
                action,
                target,
                data,
                response_variable,
            } => {
                let answer = self.call(action, target, data, response_variable.is_some(), scope);
                let answer = answer.await?;
                if let Some(name) = response_variable {
                    scope.set(name, Value::from_serialize(answer));
                }
                Ok(())
            }
            StepKind::Scene(id) => {
                self.turn().await;
                let scene = self.home.scenes.get(id);
                let unknown = || HassError::Other(format!("unknown scene: {id}"));
                let scene = scene.ok_or_else(unknown)?;
                let context = Some(self.context.clone());
                Ok(scene.activate(&self.home.sm, context)?)
            }
            StepKind::Delay(length) => {
                let length = self.length(length, scope)?;
                if !length.is_zero() {
                    self.home.sm.clock().sleep(length).await;
                }
                Ok(())
            }
            StepKind::WaitTemplate {
                template,
                timeout,
                goes_on,
            } => {
                let wait = (timeout.as_ref(), *goes_on);
                self.wait_until(template, wait, scope).await
            }
            StepKind::WaitForTrigger {
                triggers,
                timeout,
                goes_on,
            } => {
                let wait = Waited {
                    triggers,
                    is_template: false,
                    timeout: self.timeout(timeout.as_ref(), scope)?,
                    goes_on: *goes_on,
                };
                self.wait(wait, false, scope).await
            }
            StepKind::Repeat { rounds, steps } => {
                self.repeat(rounds, steps, &scope.inside(false)).await
            }
            StepKind::Choose { options, default } => {
                let mut options = options.iter();
                let fits =
                    options.find(|option| self.meets(&option.conditions, scope) == Some(true));
                let steps = fits.map_or(default, |option| &option.steps);
                self.steps(steps, scope.inside(false)).await
            }
            StepKind::If {
                conditions,
                then,
                otherwise,
            } => {
                let is_met = self.meets(conditions, scope) == Some(true);
                let steps = if is_met { then } else { otherwise };
                self.steps(steps, scope.inside(false)).await
            }
            StepKind::Parallel(branches) => {
                let branches = branches.iter();
                let branches = branches.map(|steps| self.steps(steps, scope.inside(true)));
                // All of them, and only then what one of them says.
                join_all(branches).await.into_iter().collect()
            }
            StepKind::Sequence(steps) => self.steps(steps, scope.inside(false)).await,
            StepKind::Variables(variables) => self.set(variables, scope),
            StepKind::Event { event_type, data } => {
                self.send(event_type, data, scope).await;
                Ok(())
            }
            StepKind::Stop { reason, is_error } => Err(if *is_error {
                Halt::Abort(reason.clone())
            } else {
                Halt::Stop
            }),
            StepKind::Check(check) => match self.meets(std::slice::from_ref(check), scope) {
                Some(true) => Ok(()),
                _ => Err(Halt::NotMet),
            },
        }
    }

    fn set(&self, variables: &Named, scope: &Scope) -> Result<(), Halt> {
        let mut known = scope.all();
        for (name, value) in variables {
            let value = Value::from_serialize(self.filled(value, &known)?);
            known.insert(name.clone(), value.clone());
            scope.set(name, value);
        }
        Ok(())
    }

    async fn send(&self, event_type: &str, data: &Json, scope: &Scope) {
        let data = self.filled(data, &scope.all()).unwrap_or_else(|error| {
            tracing::error!(
                target: "cave_home_automation::script",
                automation = %self.name,
                %error,
                "the data of an event have no answer and are left out — look at its `event_data`"
            );
            json!({})
        });
        let data = if data.is_null() { json!({}) } else { data };
        self.turn().await;
        let bus = &self.home.bus;
        bus.in_turn(&mut || {
            let (data, context) = (data.clone(), self.context.clone());
            let sm = &self.home.sm;
            sm.switched()
                .note_event(sm, &self.context, &self.behind_now());
            bus.fire_parts(event_type, data, EventOrigin::Local, context);
        });
    }

    async fn wait_until(
        &self,
        template: &str,
        (timeout, goes_on): (Option<&Length>, bool),
        scope: &Scope,
    ) -> Result<(), Halt> {
        let timeout = self.timeout(timeout, scope)?;
        let is_so = is_true(template, &self.home.sm, &scope.all())?;
        let watched = Watched::Template {
            value_template: template.to_owned(),
            lasting: None,
        };
        let triggers = [PlannedTrigger::new(0, watched)];
        let wait = Waited {
            triggers: &triggers,
            is_template: true,
            timeout,
            goes_on,
        };
        self.wait(wait, is_so, scope).await
    }

    fn meets(&self, checks: &[Check], scope: &Scope) -> Option<bool> {
        Moment::new(&self.home.sm, &scope.all()).meets(checks)
    }

    fn filled(&self, value: &Json, variables: &Variables) -> HassResult<Json> {
        template::filled_in(value, &self.home.sm, variables)
    }

    /// How long `length` is. If nobody can say that, the rule ends.
    fn length(&self, length: &Length, scope: &Scope) -> Result<Duration, Halt> {
        let length = duration(length, &self.home.sm, &scope.all());
        length.map_err(|error| Halt::Abort(error.to_string()))
    }

    fn timeout(&self, timeout: Option<&Length>, scope: &Scope) -> Result<Option<Duration>, Halt> {
        timeout.map(|length| self.length(length, scope)).transpose()
    }

    /// # Upstream: `homeassistant/helpers/service.py::async_prepare_call_from_config`
    async fn call(
        &self,
        action: &str,
        target: &Json,
        data: &Json,
        wants_answer: bool,
        scope: &Scope,
    ) -> HassResult<Json> {
        // What goes wrong here is no mistake of the action, but the rule can
        // go on behind it.
        let wrong = |error: HassError| HassError::Other(error.to_string());
        let (name, fields) = {
            let variables = scope.all();
            let filled = |value: &Json| self.filled(value, &variables).map_err(wrong);
            let name = if value::is_template(action) {
                let name = Template::new(action, self.home.sm.clone()).text(&variables);
                name.map_err(wrong)?.to_lowercase()
            } else {
                action.to_owned()
            };
            let mut fields = match filled(data)? {
                Json::Object(fields) => fields,
                Json::Null => Map::new(),
                other => {
                    // What is said here ends in the log, and a value can be what
                    // an entity says.
                    let kind = value::kind(&other);
                    let text =
                        format!("the data of `{action}` are a {kind}, and no names with values");
                    return Err(HassError::Other(text));
                }
            };
            if let Json::Object(target) = filled(target)? {
                for (field, mut value) in target {
                    if field == "entity_id" {
                        value = entity_ids(&value).map_err(wrong)?;
                    }
                    fields.insert(field, value);
                }
            }
            (name, fields)
        };
        let is_name = valid_entity_id(&name);
        let parts = name.split_once('.').filter(|_| is_name);
        let (domain, service) = parts
            .ok_or_else(|| HassError::Other(format!("`{action}` is not the name of an action")))?;
        self.turn().await;
        let (sm, call) = (&self.home.sm, (domain, &fields));
        sm.switched()
            .note(sm, call, &self.context, &self.behind_now());
        let (data, context) = (Some(Json::Object(fields)), Some(self.context.clone()));
        let call = self
            .home
            .services
            .call(domain, service, data, context, wants_answer);
        let answer = call.await;
        // A home that only watches refuses the call with an error of its own,
        // and the rule goes on behind it, as if the service had been carried
        // out and had said nothing: the answer of the step is empty. Only when
        // it is this home that has refused this very service — a handler could
        // give the same error in a home that does more, and then a mistake
        // would look like a success.
        if let Err(error) = &answer
            && self.is_refusal_of_this_home(error, domain, service)
        {
            return Ok(Json::Null);
        }
        match answer {
            Ok(answer) => Ok(answer.unwrap_or_default()),
            Err(error) => Err(error),
        }
    }

    /// Whether `error` is the refusal of this home that only watches, and
    /// names `domain.service`, the service that was called.
    fn is_refusal_of_this_home(&self, error: &HassError, domain: &str, service: &str) -> bool {
        let HassError::OnlyWatches {
            domain: refused,
            service: named,
        } = error
        else {
            return false;
        };
        self.home.services.only_watching()
            && refused.eq_ignore_ascii_case(domain)
            && named.eq_ignore_ascii_case(service)
    }

    /// # Upstream: `homeassistant/helpers/script.py::_async_do_step_repeat`
    async fn repeat(&self, rounds: &Rounds, steps: &[Step], scope: &Scope) -> Result<(), Halt> {
        let aborted = |error: HassError| Halt::Abort(error.to_string());
        let round = |number: usize, count: Option<usize>, item: Option<&Json>| {
            let mut said = Variables::from([
                ("first".to_owned(), Value::from(number == 1)),
                ("index".to_owned(), Value::from(number)),
            ]);
            if let Some(count) = count {
                said.insert("last".to_owned(), Value::from(number == count));
            }
            if let Some(item) = item.filter(|item| !item.is_null()) {
                said.insert("item".to_owned(), Value::from_serialize(item));
            }
            scope.define("repeat", said.into_iter().collect());
        };
        let around = |number: usize| async move {
            // The home has its turn between two rounds.
            if number > 1 {
                tokio::task::yield_now().await;
            }
            self.steps(steps, scope.inside(false)).await
        };
        match rounds {
            Rounds::Count(count) => {
                let count = self.filled(count, &scope.all()).map_err(aborted)?;
                let count = whole(&count).ok_or_else(|| {
                    let kind = value::kind(&count);
                    Halt::Abort(format!(
                        "this {kind} is no number of times to repeat something"
                    ))
                })?;
                for number in 1..=count {
                    round(number, Some(count), None);
                    around(number).await?;
                }
            }
            Rounds::ForEach(items) => {
                let items = self.filled(items, &scope.all()).map_err(aborted)?;
                let Json::Array(items) = items else {
                    let text = "what a rule does for each has to be a list";
                    return Err(Halt::Abort(text.to_owned()));
                };
                for (number, item) in (1..).zip(&items) {
                    round(number, Some(items.len()), Some(item));
                    around(number).await?;
                }
            }
            Rounds::While(conditions) => {
                for number in 1.. {
                    round(number, None, None);
                    if self.meets(conditions, scope) != Some(true) {
                        break;
                    }
                    self.is_enough(number.saturating_sub(1))?;
                    around(number).await?;
                }
            }
            Rounds::Until(conditions) => {
                for number in 1.. {
                    round(number, None, None);
                    around(number).await?;
                    if self.meets(conditions, scope) != Some(false) {
                        break;
                    }
                    self.is_enough(number)?;
                }
            }
        }
        Ok(())
    }

    /// Ends a rule that goes around for ever, after so many `rounds`.
    fn is_enough(&self, rounds: usize) -> Result<(), Halt> {
        if rounds == MANY_ROUNDS {
            tracing::warn!(
                target: "cave_home_automation::script",
                automation = %self.name,
                "a rule repeats the same steps for the {MANY_ROUNDS}th time"
            );
        }
        if rounds < MOST_ROUNDS {
            return Ok(());
        }
        Err(Halt::Abort(format!(
            "the rule has repeated the same steps {MOST_ROUNDS} times, and has been stopped"
        )))
    }

    /// Waits until one of the triggers fires or the time is up. `is_so` says
    /// that there is nothing to wait for.
    async fn wait(&self, wait: Waited<'_>, is_so: bool, scope: &Scope) -> Result<(), Halt> {
        let said = |remaining: Option<Duration>, is_done: bool, trigger: Value| {
            let remaining = remaining.map(|time| time.as_secs_f64());
            let mut said = Variables::from([
                ("remaining".to_owned(), Value::from(remaining)),
                ("completed".to_owned(), Value::from(is_done)),
            ]);
            if !wait.is_template {
                said.insert("trigger".to_owned(), trigger);
            }
            scope.set_wait(said.into_iter().collect());
        };
        let nobody = || Value::from(());
        // What the triggers know is what there was before this wait.
        let variables = scope.all();
        said(wait.timeout, is_so, nobody());
        if is_so {
            return Ok(());
        }
        let is_up = || {
            said(Some(Duration::ZERO), false, nobody());
            if wait.goes_on {
                Ok(())
            } else {
                Err(Halt::Abort("wait_for_trigger timed out".to_owned()))
            }
        };
        let clock = self.home.sm.clock();
        let until = wait.timeout.map(|timeout| clock.running() + timeout);
        let (go_on, fired) = oneshot::channel::<Firing>();
        let waiting = Arc::new(Waiting {
            name: self.name.clone(),
            go_on: Mutex::new(Some(go_on)),
        });
        let around = Around {
            sm: self.home.sm.clone(),
            bus: self.home.bus.clone(),
            follower: waiting,
            variables,
        };
        let mut attached = None;
        let mut attach = || {
            let triggers = wait.triggers.iter();
            let all = triggers.map(|trigger| Attached::new(trigger, &around));
            attached = Some(all.collect::<HassResult<Vec<_>>>());
        };
        if self.is_ahead.load(Ordering::SeqCst) {
            // It is the turn of whoever has started the run.
            attach();
        } else {
            // In its turn, so that nothing changes between its look at the
            // states and the moment from which it listens.
            self.home.bus.in_turn(&mut attach);
        }
        // The home has stopped, and ends this as well.
        let Some(attached) = attached else {
            return std::future::pending().await;
        };
        let mut attached = attached?;
        if wait.is_template {
            attached = attached.into_iter().map(Attached::armed).collect();
            if attached.iter().any(Attached::says_true) {
                // It has become so since the step has looked.
                let remaining = until.map(|until| until.saturating_sub(clock.running()));
                said(remaining, true, nobody());
                return Ok(());
            }
        }
        let timeout = async {
            match until {
                Some(until) => clock.sleep_until(until).await,
                None => std::future::pending().await,
            }
        };
        let fired = tokio::select! {
            biased;
            fired = fired => fired.ok(),
            () = timeout => None,
        };
        drop(attached);
        let Some(firing) = fired else {
            return is_up();
        };
        let remaining = until.map(|until| until.saturating_sub(clock.running()));
        let mut variables = firing.variables;
        let trigger = variables.remove("trigger");
        said(remaining, true, trigger.unwrap_or_default());
        // The variables of the trigger itself are those of the run from now on.
        for (name, value) in variables {
            scope.set(&name, value);
        }
        Ok(())
    }
}

/// What a step waits for, and how long.
struct Waited<'w> {
    triggers: &'w [PlannedTrigger],
    is_template: bool,
    timeout: Option<Duration>,
    /// Whether the rule goes on when the time is up.
    goes_on: bool,
}

/// A step that waits for a trigger, and goes on when it fires.
struct Waiting {
    /// That of the rule.
    name: String,
    go_on: Mutex<Option<oneshot::Sender<Firing>>>,
}

impl Follower for Waiting {
    fn id(&self) -> &str {
        &self.name
    }

    fn start(self: Arc<Self>, firing: Firing) {
        // Take the sender out first so the lock is released before the waiter
        // is woken.
        let sender = self.go_on.lock().take();
        if let Some(send) = sender {
            let _ = send.send(firing);
        }
    }
}

/// `value` as a number of times.
fn whole(value: &Json) -> Option<usize> {
    let number = match value {
        Json::String(text) => text.trim().parse::<i64>().ok()?,
        Json::Bool(yes) => i64::from(*yes),
        other => other.as_i64().or_else(|| {
            // As Python, without what is behind the point.
            let real = other.as_f64()?.trunc();
            format!("{real:.0}").parse().ok()
        })?,
    };
    Some(usize::try_from(number).unwrap_or(0))
}

/// The entities a target names: a list, or one of the words `all` and `none`
/// (`cv.comp_entity_ids`).
fn entity_ids(value: &Json) -> HassResult<Json> {
    let wrong = |value: &Json| {
        let kind = value::kind(value);
        HassError::Other(format!("a {kind} here is not the id of an entity"))
    };
    if let Json::String(text) = value {
        let word = text.trim().to_lowercase();
        if matches!(word.as_str(), "all" | "none") {
            return Ok(word.into());
        }
    }
    let named: Vec<&str> = match value {
        Json::String(text) => text.split(',').collect(),
        Json::Array(list) => {
            let ids = list.iter().map(|id| id.as_str().ok_or_else(|| wrong(id)));
            ids.collect::<HassResult<_>>()?
        }
        other => return Err(wrong(other)),
    };
    let ids = named.into_iter().map(|id| {
        let id = id.trim().to_lowercase();
        if valid_entity_id(&id) {
            Ok(Json::String(id))
        } else {
            Err(wrong(&Json::String(id)))
        }
    });
    ids.collect::<HassResult<Vec<_>>>().map(Json::Array)
}

/// The variables of `named`, asked one after the other, with what is `known`.
/// Those that are known already keep their value.
///
/// # Upstream: `homeassistant/helpers/script_variables.py::ScriptVariables.async_render`
pub fn asked(
    named: &Named,
    mut known: Variables,
    ask: impl Fn(&Json, &Variables) -> HassResult<Json>,
) -> HassResult<Variables> {
    for (name, value) in named {
        if !known.contains_key(name) {
            let value = ask(value, &known)?;
            known.insert(name.clone(), Value::from_serialize(value));
        }
    }
    Ok(known)
}

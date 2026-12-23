// SPDX-License-Identifier: Apache-2.0
//! Script runner — port of `homeassistant/helpers/script.py`.
//!
//! A script is a sequence of [`Action`]s executed in order; each
//! action variant maps 1:1 to one of HA's `_async_step_*` methods.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py`

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::automation::conditions::{Condition, all_met};
use crate::automation::triggers::Trigger;
use crate::automation::watch::{Attached, Follower};
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::EventBus;
use crate::service::ServiceRegistry;
use crate::state::StateMachine;

/// Sequence of [`Action`]s.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py::Script`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Script {
    pub name: String,
    pub sequence: Vec<Action>,
}

/// One step inside a [`Script`] sequence.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py`
///   (`_async_step_*` methods)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Call a service.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_call_service`
    Service {
        domain: String,
        service: String,
        #[serde(default)]
        data: Value,
    },

    /// Activate a scene by id.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_scene`
    Scene { scene_id: String },

    /// Sleep for `milliseconds` ms.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_delay`
    Delay { milliseconds: u64 },

    /// Wait until a [`Trigger`] fires (or `timeout_ms` elapses).
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_wait_for_trigger`
    WaitForTrigger {
        trigger: Trigger,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },

    /// Repeat the body `count` times.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_repeat`
    Repeat { count: u32, sequence: Vec<Self> },

    /// First branch whose `conditions` pass runs its sequence; if none
    /// matches and `default` is set, that runs. A condition that cannot be
    /// answered does not pass, here and in [`Action::If`].
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_choose`
    Choose {
        choose: Vec<ChooseBranch>,
        #[serde(default)]
        default: Vec<Self>,
    },

    /// Conditional execution.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_async_step_if`
    If {
        #[serde(rename = "if")]
        condition: Condition,
        then: Vec<Self>,
        #[serde(default)]
        otherwise: Vec<Self>,
    },
}

/// One branch of a `choose` action.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChooseBranch {
    pub conditions: Vec<Condition>,
    pub sequence: Vec<Action>,
}

/// Resources passed through a script execution.
#[derive(Clone)]
pub struct ScriptContext {
    pub sm: Arc<StateMachine>,
    pub services: Arc<ServiceRegistry>,
    pub bus: Arc<dyn EventBus>,
    pub scenes: Arc<crate::scene::SceneRegistry>,
}

impl ScriptContext {
    #[must_use]
    pub fn new(
        sm: Arc<StateMachine>,
        services: Arc<ServiceRegistry>,
        bus: Arc<dyn EventBus>,
        scenes: Arc<crate::scene::SceneRegistry>,
    ) -> Self {
        Self {
            sm,
            services,
            bus,
            scenes,
        }
    }
}

impl Script {
    /// New named script.
    #[must_use]
    pub fn new(name: impl Into<String>, sequence: Vec<Action>) -> Self {
        Self {
            name: name.into(),
            sequence,
        }
    }

    /// Run the script to completion.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py::Script.async_run`
    pub async fn run(&self, ctx: &ScriptContext, context: Option<Context>) -> HassResult<()> {
        let context = context.unwrap_or_default();
        let ahead = Ahead::default();
        self.run_until(ctx, &context, ahead, Arc::default()).await
    }

    /// What a run that starts at this moment does before its task has its first
    /// turn: it goes as far as its first wait.
    pub(crate) fn begin(&self, home: &ScriptContext) -> Ahead {
        let mut ahead = Ahead::default();
        ahead.go_through(&self.sequence, &self.name, home);
        ahead
    }

    /// The same as [`run`](Self::run) for a run that has begun with `ahead`,
    /// and that somebody can end. With `is_over` set there is no further step,
    /// and this does not return any more: whoever sets it drops the run.
    pub(crate) async fn run_until(
        &self,
        home: &ScriptContext,
        context: &Context,
        ahead: Ahead,
        is_over: Arc<AtomicBool>,
    ) -> HassResult<()> {
        let mut run = Run {
            name: &self.name,
            home,
            context,
            ahead,
            is_over,
        };
        run.steps(&self.sequence).await
    }
}

/// The part of a run that comes before its first turn.
///
/// The task of a run has to wait for that turn, and in the meantime a button
/// that was pressed can be let go. A rule that waits for this in its first
/// step must not miss it, so the wait begins with the run itself. If it stands
/// inside a block, which way the run takes to it is decided then as well.
#[derive(Default)]
pub(crate) struct Ahead {
    /// The [`way`] at each `if` and `choose` the run comes to.
    ways: VecDeque<usize>,
    wait: Option<HassResult<Wait>>,
}

impl Ahead {
    /// Goes through `steps` up to the first that takes time. Returns whether
    /// there is none: the run goes on behind them then.
    fn go_through(&mut self, steps: &[Action], name: &str, home: &ScriptContext) -> bool {
        steps.iter().all(|step| match step {
            Action::WaitForTrigger {
                trigger,
                timeout_ms,
            } => {
                self.wait = Some(Wait::begin(trigger, *timeout_ms, name, home));
                false
            }
            Action::If { .. } | Action::Choose { .. } => {
                let way = way(step, home);
                self.ways.push_back(way);
                self.go_through(steps_on(way, step), name, home)
            }
            // The first time around, and no further.
            Action::Repeat { count, sequence } if *count > 0 => {
                self.go_through(sequence, name, home);
                false
            }
            Action::Repeat { .. } => true,
            Action::Service { .. } | Action::Scene { .. } | Action::Delay { .. } => false,
        })
    }
}

/// The number of the way that `step` takes at this moment: of the option of a
/// `choose`, with the default actions behind them, and 0 or 1 for the `then`
/// or the `else` of an `if`.
fn way(step: &Action, home: &ScriptContext) -> usize {
    match step {
        Action::If { condition, .. } => {
            usize::from(!all_met(std::slice::from_ref(condition), &home.sm))
        }
        Action::Choose { choose, .. } => {
            let mut options = choose.iter();
            let fits = |option: &ChooseBranch| all_met(&option.conditions, &home.sm);
            options.position(fits).unwrap_or(choose.len())
        }
        _ => 0,
    }
}

/// The steps on that way.
fn steps_on(way: usize, step: &Action) -> &[Action] {
    match step {
        Action::If { then, .. } if way == 0 => then,
        Action::If { otherwise, .. } => otherwise,
        Action::Choose { choose, default } => {
            choose.get(way).map_or(default, |option| &option.sequence)
        }
        _ => &[],
    }
}

/// A script while it runs.
struct Run<'a> {
    name: &'a str,
    home: &'a ScriptContext,
    context: &'a Context,
    ahead: Ahead,
    is_over: Arc<AtomicBool>,
}

impl Run<'_> {
    async fn steps(&mut self, steps: &[Action]) -> HassResult<()> {
        for step in steps {
            if self.is_over.load(Ordering::SeqCst) {
                return std::future::pending().await;
            }
            self.step(step).await?;
        }
        Ok(())
    }

    fn step<'a>(&'a mut self, step: &'a Action) -> BoxFuture<'a, HassResult<()>> {
        let (name, home) = (self.name, self.home);
        Box::pin(async move {
            match step {
                Action::Service {
                    domain,
                    service,
                    data,
                } => {
                    let (data, context) = (Some(data.clone()), Some(self.context.clone()));
                    let call = home.services.call(domain, service, data, context, false);
                    call.await.map(|_| ())
                }
                Action::Scene { scene_id } => {
                    let scene = home
                        .scenes
                        .get(scene_id)
                        .ok_or_else(|| HassError::Other(format!("unknown scene: {scene_id}")))?;
                    scene.activate(&home.sm, Some(self.context.clone()))
                }
                Action::Delay { milliseconds } => {
                    let time = Duration::from_millis(*milliseconds);
                    home.sm.clock().sleep(time).await;
                    Ok(())
                }
                Action::WaitForTrigger {
                    trigger,
                    timeout_ms,
                } => {
                    let mut wait = self.ahead.wait.take();
                    if wait.is_none() {
                        // In its turn, so that nothing changes between its look
                        // at the states and the moment from which it listens.
                        let begin = || Wait::begin(trigger, *timeout_ms, name, home);
                        home.bus.in_turn(&mut || wait = Some(begin()));
                    }
                    match wait {
                        Some(wait) => wait?.end().await,
                        // The home has stopped, and ends this as well.
                        None => std::future::pending().await,
                    }
                }
                Action::Repeat { count, sequence } => {
                    for _ in 0..*count {
                        self.steps(sequence).await?;
                    }
                    Ok(())
                }
                Action::If { .. } | Action::Choose { .. } => {
                    let way = self.ahead.ways.pop_front();
                    let way = way.unwrap_or_else(|| self::way(step, home));
                    self.steps(steps_on(way, step)).await
                }
            }
        })
    }
}

/// A step that waits for a trigger, and goes on when it fires.
struct Waiting {
    /// That of the script.
    name: String,
    go_on: Mutex<Option<oneshot::Sender<()>>>,
}

impl Follower for Waiting {
    fn name(&self) -> &str {
        &self.name
    }

    fn start(self: Arc<Self>, _context: Context) {
        // Take the sender out first so the lock is released before the waiter
        // is woken.
        let sender = self.go_on.lock().take();
        if let Some(send) = sender {
            let _ = send.send(());
        }
    }
}

/// A wait for a trigger that has begun.
struct Wait {
    fired: oneshot::Receiver<()>,
    /// The end of the time it has, if it has not all the time in the world.
    timeout: Option<BoxFuture<'static, ()>>,
    trigger: Attached,
}

impl Wait {
    fn begin(
        trigger: &Trigger,
        timeout_ms: Option<u64>,
        name: &str,
        home: &ScriptContext,
    ) -> HassResult<Self> {
        let (go_on, fired) = oneshot::channel::<()>();
        let waiting = Arc::new(Waiting {
            name: name.to_owned(),
            go_on: Mutex::new(Some(go_on)),
        });
        let timeout = timeout_ms.map(Duration::from_millis);
        Ok(Self {
            fired,
            timeout: timeout.map(|time| home.sm.clock().sleep(time).boxed()),
            trigger: Attached::new(trigger, &home.sm, &home.bus, waiting)?,
        })
    }

    /// Waits until the trigger fires.
    async fn end(self) -> HassResult<()> {
        let timeout = async {
            match self.timeout {
                Some(timeout) => timeout.await,
                None => std::future::pending().await,
            }
        };
        let result = tokio::select! {
            biased;
            fired = self.fired => fired.map_err(|_| "wait_for_trigger cancelled"),
            () = timeout => Err("wait_for_trigger timed out"),
        };
        drop(self.trigger);
        result.map_err(HassError::msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_bus::InMemoryEventBus;
    use crate::service::{SupportsResponse, service_handler};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn make_ctx() -> ScriptContext {
        let bus: Arc<dyn EventBus> = Arc::new(InMemoryEventBus::new());
        let sm = Arc::new(StateMachine::new(bus.clone()));
        let services = Arc::new(ServiceRegistry::new(bus.clone()));
        let scenes = Arc::new(crate::scene::SceneRegistry::new());
        ScriptContext::new(sm, services, bus, scenes)
    }

    /// Upstream-test: `tests/helpers/test_script.py::test_calling_service_basic`
    #[tokio::test]
    async fn script_runs_service_action() -> TestResult {
        let ctx = make_ctx();
        let counter = Arc::new(AtomicUsize::new(0));
        let c = counter.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        ctx.services
            .register("light", "turn_on", handler, None, SupportsResponse::None);
        let script = Script::new(
            "Bedtime",
            vec![Action::Service {
                domain: "light".into(),
                service: "turn_on".into(),
                data: Value::Null,
            }],
        );
        script.run(&ctx, None).await?;
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_script.py::test_delay_basic`
    #[tokio::test(start_paused = true)]
    async fn script_delay_waits() -> TestResult {
        let ctx = make_ctx();
        let script = Script::new(
            "Wait",
            vec![Action::Delay {
                milliseconds: 5_000,
            }],
        );
        let start = tokio::time::Instant::now();
        let fut = script.run(&ctx, None);
        tokio::pin!(fut);
        let advance = tokio::time::advance(Duration::from_secs(5));
        let ((), outcome) = tokio::join!(advance, fut.as_mut());
        outcome?;
        assert!(start.elapsed() >= Duration::from_secs(5));
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_script.py::test_choose`
    #[tokio::test]
    async fn script_choose_picks_branch() -> TestResult {
        let ctx = make_ctx();
        ctx.sm
            .async_set("light.kitchen", "on", BTreeMap::new(), false, None)?;
        let flag = Arc::new(AtomicUsize::new(0));
        let f = flag.clone();
        let handler = service_handler(move |_call| {
            let f = f.clone();
            async move {
                f.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        ctx.services
            .register("test", "mark", handler, None, SupportsResponse::None);
        let script = Script::new(
            "Choose",
            vec![Action::Choose {
                choose: vec![ChooseBranch {
                    conditions: vec![Condition::State {
                        entity_id: "light.kitchen".into(),
                        state: crate::automation::conditions::ConditionStateValue::Single(
                            "on".into(),
                        ),
                    }],
                    sequence: vec![Action::Service {
                        domain: "test".into(),
                        service: "mark".into(),
                        data: Value::Null,
                    }],
                }],
                default: vec![],
            }],
        );
        script.run(&ctx, None).await?;
        assert_eq!(flag.load(Ordering::SeqCst), 1);
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_script.py::test_repeat_count`
    #[tokio::test]
    async fn script_repeat_iterates() -> TestResult {
        let ctx = make_ctx();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        ctx.services
            .register("test", "tick", handler, None, SupportsResponse::None);
        let script = Script::new(
            "Repeat",
            vec![Action::Repeat {
                count: 4,
                sequence: vec![Action::Service {
                    domain: "test".into(),
                    service: "tick".into(),
                    data: Value::Null,
                }],
            }],
        );
        script.run(&ctx, None).await?;
        assert_eq!(count.load(Ordering::SeqCst), 4);
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_script.py::test_if_action`
    #[tokio::test]
    async fn script_if_branches() -> TestResult {
        let ctx = make_ctx();
        ctx.sm
            .async_set("light.kitchen", "off", BTreeMap::new(), false, None)?;
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        ctx.services
            .register("test", "other", handler, None, SupportsResponse::None);
        let script = Script::new(
            "If",
            vec![Action::If {
                condition: Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: crate::automation::conditions::ConditionStateValue::Single("on".into()),
                },
                then: vec![],
                otherwise: vec![Action::Service {
                    domain: "test".into(),
                    service: "other".into(),
                    data: Value::Null,
                }],
            }],
        );
        script.run(&ctx, None).await?;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[tokio::test]
    async fn script_wait_for_trigger_resumes_on_matching_event() -> TestResult {
        let ctx = make_ctx();
        let script = Script::new(
            "Wait",
            vec![Action::WaitForTrigger {
                trigger: Trigger::State {
                    entity_id: "light.kitchen".into(),
                    from: None,
                    to: Some("on".into()),
                },
                timeout_ms: Some(5_000),
            }],
        );
        let sm = ctx.sm.clone();
        // `run` is polled first and subscribes; the state change then wakes it.
        let run = script.run(&ctx, None);
        let fire = async move {
            tokio::task::yield_now().await;
            sm.async_set("light.kitchen", "off", BTreeMap::new(), false, None)?;
            sm.async_set("light.kitchen", "on", BTreeMap::new(), false, None)
        };
        let (ran, fired) = tokio::join!(run, fire);
        fired?;
        ran?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn script_wait_for_trigger_times_out() -> TestResult {
        let ctx = make_ctx();
        let script = Script::new(
            "Wait",
            vec![Action::WaitForTrigger {
                trigger: Trigger::State {
                    entity_id: "light.kitchen".into(),
                    from: None,
                    to: Some("on".into()),
                },
                timeout_ms: Some(50),
            }],
        );
        let err = script
            .run(&ctx, None)
            .await
            .err()
            .ok_or("waiting for a trigger that never fires should time out")?;
        assert_eq!(err.to_string(), "wait_for_trigger timed out");
        Ok(())
    }
}

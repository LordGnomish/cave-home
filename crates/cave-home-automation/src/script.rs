// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Script runner — port of `homeassistant/helpers/script.py`.
//!
//! A script is a sequence of [`Action`]s executed in order; each
//! action variant maps 1:1 to one of HA's `_async_step_*` methods.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py`

pub(crate) mod run;
pub(crate) mod scope;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::automation::conditions::Condition;
use crate::automation::plan::{Plan, Step};
use crate::automation::triggers::Trigger;
use crate::context::Context;
use crate::error::HassResult;
use crate::event_bus::EventBus;
use crate::service::ServiceRegistry;
use crate::state::StateMachine;
use crate::template::{self, Variables};

/// Sequence of [`Action`]s.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py::Script`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Script {
    pub name: String,
    pub sequence: Vec<Action>,
    /// The steps with everything a person can write in them. They are run
    /// instead of the `sequence` if they are there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Box<Plan>>,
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
            plan: None,
        }
    }

    /// The steps of `plan`, with its variables. Its triggers and conditions, and
    /// how often it can run at a time, are for whoever starts it.
    #[must_use]
    pub fn of_plan(name: impl Into<String>, plan: Plan) -> Self {
        Self {
            name: name.into(),
            sequence: Vec::new(),
            plan: Some(Box::new(plan)),
        }
    }

    /// Run the script to completion.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/script.py::Script.async_run`
    pub async fn run(&self, ctx: &ScriptContext, context: Option<Context>) -> HassResult<()> {
        self.run_with(ctx, context, &Map::new()).await
    }

    /// [`run`](Self::run) with values that whoever starts it gives. One of
    /// these takes the place of a variable of the script with the same name.
    ///
    /// # Errors
    /// Those of [`run`](Self::run), or a variable has no answer. No step has been
    /// done then.
    pub async fn run_with(
        &self,
        ctx: &ScriptContext,
        context: Option<Context>,
        given: &Map<String, Value>,
    ) -> HassResult<()> {
        let context = context.unwrap_or_default();
        let behind = ctx.sm.switched().behind_context(&ctx.sm, &context);
        let mut run = run::Run::new(ctx.clone(), context, &self.name);
        run.behind = behind;
        let value = |(name, value): (&String, &Value)| {
            (name.clone(), minijinja::Value::from_serialize(value))
        };
        let given: Variables = given.iter().map(value).collect();
        let Some(plan) = &self.plan else {
            let steps: Vec<Step> = self.sequence.iter().map(Step::from).collect();
            return run.to_the_end(&steps, given).await;
        };
        let ask = |value: &Value, known: &Variables| template::filled_in(value, &ctx.sm, known);
        let variables = run::asked(&plan.variables, given, ask)?;
        run.to_the_end(&plan.steps, variables).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_bus::InMemoryEventBus;
    use crate::service::{SupportsResponse, service_handler};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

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

// SPDX-License-Identifier: Apache-2.0
//! Automation engine — port of
//! `homeassistant/components/automation/__init__.py`.
//!
//! Wiring (one per automation):
//! - each trigger listens to the event bus, or waits for the clock of the home
//!   ([`StateMachine::clock`]), for which all rules share one timer,
//! - condition list evaluated in declaration order,
//! - action sequence executed via [`crate::script::Script`].
//!
//! A rule runs once at a time (`mode: single`, the default of Home Assistant
//! and the only mode there is here): a trigger that reacts while the rule is
//! still running, in a delay for instance, does not start it again. The run
//! ends before its last step when the rule is turned off, or when its handle is
//! dropped because it is taken away or another one takes its place.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py`

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::task::{AbortHandle, JoinHandle};

use crate::automation::conditions::{Condition, all_met};
use crate::automation::triggers::Trigger;
use crate::automation::watch::{Attached, Follower};
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::EventBus;
use crate::scene::SceneRegistry;
use crate::script::{Action, Ahead, Script, ScriptContext};
use crate::service::ServiceRegistry;
use crate::state::StateMachine;

/// YAML-equivalent declaration of a single automation rule.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::CONF_AUTOMATION`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationConfig {
    /// Stable id — what cavectl + portal use to refer to this automation.
    pub id: String,
    /// User-facing alias ("Akşam Lambaları").
    #[serde(default)]
    pub alias: Option<String>,
    /// One or more triggers (any of them activates the rule).
    #[serde(default)]
    pub triggers: Vec<Trigger>,
    /// Conditions — every condition must pass.
    #[serde(default)]
    pub conditions: Vec<Condition>,
    /// Action sequence.
    #[serde(default)]
    pub actions: Vec<Action>,
    /// Initially enabled?
    #[serde(default = "yes_default")]
    pub enabled: bool,
}

const fn yes_default() -> bool {
    true
}

/// Live record of a registered automation.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::AutomationEntity`
#[derive(Debug, Clone, Serialize)]
pub struct Automation {
    pub config: AutomationConfig,
    pub enabled: bool,
    pub last_triggered: Option<time::OffsetDateTime>,
    pub run_count: u64,
    pub error_count: u64,
}

/// The run a rule has at the moment.
struct Run {
    task: AbortHandle,
    /// Tells the run that there is no step after the one it is at.
    is_over: Arc<AtomicBool>,
}

impl Run {
    fn end(self) {
        // Both, because a task goes on to the next moment in which it waits.
        self.is_over.store(true, Ordering::SeqCst);
        self.task.abort();
    }
}

/// A rule at work: its triggers, and what they start.
struct Rule {
    id: String,
    conditions: Vec<Condition>,
    script: Script,
    home: ScriptContext,
    /// As those who ask for it see it.
    automation: RwLock<Automation>,
    /// The only one it has at a time. One that has come to its end stays here
    /// until the next.
    run: Mutex<Option<Run>>,
    /// What starts it, until its [`AutomationHandle`] is dropped.
    triggers: Mutex<Vec<Attached>>,
}

impl Follower for Rule {
    /// A rule that is turned off watches as well: what changes in the
    /// meantime is no news when it is turned on again.
    fn is_on(&self) -> bool {
        self.automation.read().enabled
    }

    fn start(self: Arc<Self>, context: Context) {
        if !self.is_on() || !all_met(&self.conditions, &self.home.sm) {
            return;
        }
        if self.begin(context).is_none() {
            tracing::warn!(
                target: "cave_home_automation::engine",
                automation = %self.id,
                "the automation is still running and is not started again"
            );
        }
    }
}

impl Rule {
    /// Starts a run, unless there is one.
    fn begin(self: &Arc<Self>, context: Context) -> Option<JoinHandle<HassResult<()>>> {
        let mut run = self.run.lock();
        if run.as_ref().is_some_and(|run| !run.task.is_finished()) {
            return None;
        }
        let ahead = self.script.begin(&self.home);
        let is_over = Arc::<AtomicBool>::default();
        let task = tokio::spawn(self.clone().go(context, ahead, is_over.clone()));
        *run = Some(Run {
            task: task.abort_handle(),
            is_over,
        });
        drop(run);
        Some(task)
    }

    /// The same for somebody who wants it now. `None` if its conditions count
    /// and are not met.
    fn begin_by_hand(
        self: &Arc<Self>,
        context: Context,
        skip_condition: bool,
    ) -> HassResult<Option<JoinHandle<HassResult<()>>>> {
        if !skip_condition && !all_met(&self.conditions, &self.home.sm) {
            return Ok(None);
        }
        let is_busy = || HassError::Other(format!("the automation is still running: {}", self.id));
        self.begin(context).ok_or_else(is_busy).map(Some)
    }

    /// The run.
    async fn go(
        self: Arc<Self>,
        context: Context,
        ahead: Ahead,
        is_over: Arc<AtomicBool>,
    ) -> HassResult<()> {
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
        done
    }

    fn turn_off(&self) {
        self.automation.write().enabled = false;
        // Behind the flag. A trigger that has just started a run or a wait has
        // finished with that before it lets this one in, and from then on none
        // starts anything.
        for trigger in self.triggers.lock().iter() {
            trigger.stop_waiting();
        }
        self.end_run();
    }

    /// Ends the run, if there is one. The rule is free for the next at once.
    fn end_run(&self) {
        let run = self.run.lock().take();
        if let Some(run) = run {
            run.end();
        }
    }
}

/// Handle returned from [`AutomationEngine::register`]. Once it is dropped the
/// automation is over: its triggers do not start it any more, and what it was
/// doing ends.
pub struct AutomationHandle(Arc<Rule>);

impl Drop for AutomationHandle {
    fn drop(&mut self) {
        // First what could start a run.
        let triggers = std::mem::take(&mut *self.0.triggers.lock());
        drop(triggers);
        self.0.end_run();
    }
}

/// The automation runtime.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::AutomationManager`
pub struct AutomationEngine {
    automations: RwLock<HashMap<String, Arc<Rule>>>,
    sm: Arc<StateMachine>,
    services: Arc<ServiceRegistry>,
    bus: Arc<dyn EventBus>,
    scenes: Arc<SceneRegistry>,
}

impl std::fmt::Debug for AutomationEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutomationEngine")
            .field(
                "automations",
                &self.automations.read().keys().cloned().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl AutomationEngine {
    /// Build a new engine wired to the shared state machine + service
    /// registry + event bus + scene registry.
    #[must_use]
    pub fn new(
        sm: Arc<StateMachine>,
        services: Arc<ServiceRegistry>,
        bus: Arc<dyn EventBus>,
        scenes: Arc<SceneRegistry>,
    ) -> Self {
        Self {
            automations: RwLock::default(),
            sm,
            services,
            bus,
            scenes,
        }
    }

    /// Register an automation; returns an [`AutomationHandle`] whose
    /// `Drop` unsubscribes the triggers.
    ///
    /// # Errors
    /// One of the triggers can never fire as it stands there, or there is no
    /// Tokio runtime for one that goes by the clock. The automation that had
    /// this id stays the one it was then.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::async_setup_entry`
    pub fn register(&self, config: AutomationConfig) -> HassResult<AutomationHandle> {
        let id = config.id.clone();
        let name = config.alias.clone().unwrap_or_else(|| id.clone());
        let triggers = config.triggers.clone();
        let rule = Arc::new(Rule {
            id: id.clone(),
            conditions: config.conditions.clone(),
            script: Script::new(name, config.actions.clone()),
            home: self.home(),
            automation: RwLock::new(Automation {
                enabled: config.enabled,
                config,
                last_triggered: None,
                run_count: 0,
                error_count: 0,
            }),
            run: Mutex::default(),
            triggers: Mutex::default(),
        });
        let handle = AutomationHandle(rule.clone());
        for trigger in &triggers {
            let trigger = Attached::new(trigger, &self.sm, &self.bus, rule.clone())?;
            rule.triggers.lock().push(trigger);
        }
        let before = self.automations.write().insert(id, rule);
        drop(before);
        Ok(handle)
    }

    /// What the actions of an automation need.
    fn home(&self) -> ScriptContext {
        ScriptContext::new(
            self.sm.clone(),
            self.services.clone(),
            self.bus.clone(),
            self.scenes.clone(),
        )
    }

    /// Disable an automation by id. Returns true if found.
    ///
    /// What it is doing ends, before its next step at the latest, and a trigger
    /// that waits for what has to last does not wait any longer.
    ///
    /// # Upstream: `homeassistant/components/automation/__init__.py::async_turn_off`
    #[must_use]
    pub fn disable(&self, id: &str) -> bool {
        let rule = self.rule(id);
        rule.is_some_and(|rule| {
            rule.turn_off();
            true
        })
    }

    /// Enable an automation by id. Returns true if found.
    #[must_use]
    pub fn enable(&self, id: &str) -> bool {
        let rule = self.rule(id);
        rule.is_some_and(|rule| {
            rule.automation.write().enabled = true;
            true
        })
    }

    fn rule(&self, id: &str) -> Option<Arc<Rule>> {
        self.automations.read().get(id).cloned()
    }

    /// Snapshot of registered automations.
    #[must_use]
    pub fn list(&self) -> Vec<Automation> {
        let rules: Vec<Arc<Rule>> = self.automations.read().values().cloned().collect();
        let automations = rules.iter().map(|rule| rule.automation.read().clone());
        automations.collect()
    }

    /// Lookup a single automation.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Automation> {
        self.rule(id).map(|rule| rule.automation.read().clone())
    }

    /// Runs the automation `id` once, whatever its triggers say and also if it
    /// is turned off, and waits until it has done all of its steps. With
    /// `skip_condition` its conditions do not count, which is what
    /// `automation.trigger` of Home Assistant does unless it is told otherwise.
    ///
    /// Returns whether it has run: `false` if its conditions are not met. It is
    /// a run like any other. It goes on if nobody waits for this any more, and
    /// ends when the automation is turned off.
    ///
    /// # Errors
    /// There is no such automation, it is at work already, a step has failed,
    /// somebody has ended it, or the home has stopped.
    ///
    /// # Upstream: `homeassistant/components/automation/__init__.py::async_trigger`
    pub async fn run_manual(
        &self,
        id: &str,
        context: Option<Context>,
        skip_condition: bool,
    ) -> HassResult<bool> {
        let rule = self
            .rule(id)
            .ok_or_else(|| HassError::Other(format!("unknown automation: {id}")))?;
        let context = context.unwrap_or_default();
        let mut begun = Err(HassError::msg("nothing starts any more in this home"));
        self.bus
            .in_turn(&mut || begun = rule.begin_by_hand(context.clone(), skip_condition));
        let Some(run) = begun? else {
            return Ok(false);
        };
        let ended = |_| {
            HassError::Other(format!(
                "the automation was ended before its last step: {id}"
            ))
        };
        run.await.map_err(ended)?.map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::conditions::ConditionStateValue;
    use crate::event_bus::InMemoryEventBus;
    use crate::service::{SupportsResponse, service_handler};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn make_engine() -> (
        Arc<AutomationEngine>,
        Arc<StateMachine>,
        Arc<ServiceRegistry>,
    ) {
        let bus: Arc<dyn EventBus> = Arc::new(InMemoryEventBus::new());
        let sm = Arc::new(StateMachine::new(bus.clone()));
        let services = Arc::new(ServiceRegistry::new(bus.clone()));
        let scenes = Arc::new(SceneRegistry::new());
        let engine = Arc::new(AutomationEngine::new(
            sm.clone(),
            services.clone(),
            bus.clone(),
            scenes,
        ));
        (engine, sm, services)
    }

    /// Upstream-test: `tests/components/automation/test_init.py::test_service_data_not_a_dict`
    /// (conceptually re-ported: a state trigger fires the action sequence).
    #[tokio::test]
    async fn engine_runs_actions_on_state_trigger() -> TestResult {
        let (engine, sm, services) = make_engine();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        services.register("notify", "ring", handler, None, SupportsResponse::None);

        let cfg = AutomationConfig {
            id: "doorbell".into(),
            alias: Some("Doorbell".into()),
            triggers: vec![Trigger::State {
                entity_id: "binary_sensor.doorbell".into(),
                from: None,
                to: Some("on".into()),
            }],
            conditions: vec![],
            actions: vec![Action::Service {
                domain: "notify".into(),
                service: "ring".into(),
                data: serde_json::Value::Null,
            }],
            enabled: true,
        };
        let _handle = engine.register(cfg)?;

        sm.async_set(
            "binary_sensor.doorbell",
            "off",
            BTreeMap::new(),
            false,
            None,
        )?;
        sm.async_set("binary_sensor.doorbell", "on", BTreeMap::new(), false, None)?;

        // Give the spawned task a moment to run.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let listed = engine.list();
        let item = listed
            .iter()
            .find(|a| a.config.id == "doorbell")
            .ok_or("engine.list() should contain the doorbell automation")?;
        assert_eq!(item.run_count, 1);
        Ok(())
    }

    #[tokio::test]
    async fn engine_skips_when_condition_fails() -> TestResult {
        let (engine, sm, services) = make_engine();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        services.register("test", "tick", handler, None, SupportsResponse::None);

        let cfg = AutomationConfig {
            id: "guard".into(),
            alias: None,
            triggers: vec![Trigger::State {
                entity_id: "binary_sensor.motion".into(),
                from: None,
                to: Some("on".into()),
            }],
            conditions: vec![Condition::State {
                entity_id: "switch.guard".into(),
                state: ConditionStateValue::Single("on".into()),
            }],
            actions: vec![Action::Service {
                domain: "test".into(),
                service: "tick".into(),
                data: serde_json::Value::Null,
            }],
            enabled: true,
        };
        let _handle = engine.register(cfg)?;

        // Switch is off → condition fails → no service call.
        sm.async_set("switch.guard", "off", BTreeMap::new(), false, None)?;
        sm.async_set("binary_sensor.motion", "on", BTreeMap::new(), false, None)?;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0);

        // Now turn the switch on — next motion should fire.
        sm.async_set("switch.guard", "on", BTreeMap::new(), false, None)?;
        sm.async_set("binary_sensor.motion", "off", BTreeMap::new(), false, None)?;
        sm.async_set("binary_sensor.motion", "on", BTreeMap::new(), false, None)?;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[tokio::test]
    async fn disable_stops_triggering() -> TestResult {
        let (engine, sm, services) = make_engine();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        services.register("test", "tick", handler, None, SupportsResponse::None);

        let cfg = AutomationConfig {
            id: "toggle".into(),
            alias: None,
            triggers: vec![Trigger::State {
                entity_id: "binary_sensor.motion".into(),
                from: None,
                to: Some("on".into()),
            }],
            conditions: vec![],
            actions: vec![Action::Service {
                domain: "test".into(),
                service: "tick".into(),
                data: serde_json::Value::Null,
            }],
            enabled: true,
        };
        let _handle = engine.register(cfg)?;
        assert!(engine.disable("toggle"));
        sm.async_set("binary_sensor.motion", "on", BTreeMap::new(), false, None)?;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn enable_and_disable_report_whether_the_id_exists() -> TestResult {
        let (engine, _sm, _services) = make_engine();
        assert!(!engine.disable("ghost"));
        assert!(!engine.enable("ghost"));
        let cfg = AutomationConfig {
            id: "toggle".into(),
            alias: None,
            triggers: vec![],
            conditions: vec![],
            actions: vec![],
            enabled: true,
        };
        let _handle = engine.register(cfg)?;
        assert!(engine.disable("toggle"));
        assert_eq!(engine.get("toggle").map(|a| a.enabled), Some(false));
        assert!(engine.enable("toggle"));
        assert_eq!(engine.get("toggle").map(|a| a.enabled), Some(true));
        Ok(())
    }

    #[tokio::test]
    async fn run_manual_runs_actions_and_rejects_unknown_ids() -> TestResult {
        let (engine, _sm, services) = make_engine();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        services.register("test", "tick", handler, None, SupportsResponse::None);
        let cfg = AutomationConfig {
            id: "manual".into(),
            alias: None,
            triggers: vec![],
            conditions: vec![],
            actions: vec![Action::Service {
                domain: "test".into(),
                service: "tick".into(),
                data: serde_json::Value::Null,
            }],
            enabled: true,
        };
        let _handle = engine.register(cfg)?;
        assert!(engine.run_manual("manual", None, false).await?);
        assert_eq!(count.load(Ordering::SeqCst), 1);

        let err = engine
            .run_manual("ghost", None, false)
            .await
            .err()
            .ok_or("run_manual(ghost) should fail for an unknown id")?;
        assert_eq!(err.to_string(), "unknown automation: ghost");
        assert_eq!(count.load(Ordering::SeqCst), 1);
        Ok(())
    }
}

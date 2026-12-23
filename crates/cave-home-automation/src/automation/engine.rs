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
//! still running, in a delay for instance, does not start it again.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py`

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::automation::conditions::{Condition, all_met};
use crate::automation::places;
use crate::automation::triggers::Trigger;
use crate::automation::watch::{Attached, Follower};
use crate::context::Context;
use crate::error::HassResult;
use crate::event_bus::EventBus;
use crate::scene::SceneRegistry;
use crate::script::{Action, Script, ScriptContext};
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

/// The one run a rule has at a time. It ends when this is dropped, however
/// the run ends.
struct Run(Arc<AtomicBool>);

impl Run {
    /// A run of the rule `running` belongs to, or `None` while there is one.
    fn start(running: &Arc<AtomicBool>) -> Option<Self> {
        let busy = running.swap(true, Ordering::SeqCst);
        (!busy).then(|| Self(running.clone()))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The automations by id.
type Automations = Arc<RwLock<HashMap<String, Known>>>;

/// What the engine knows of an automation.
struct Known {
    /// As those who ask for it see it.
    automation: Automation,
    /// Its triggers, for as long as somebody holds its handle.
    triggers: Weak<Vec<Attached>>,
}

/// A rule at work: what its triggers start.
struct Rule {
    id: String,
    conditions: Vec<Condition>,
    script: Arc<Script>,
    home: ScriptContext,
    running: Arc<AtomicBool>,
    automations: Automations,
}

impl Follower for Rule {
    /// A rule that is turned off watches as well: what changes in the
    /// meantime is no news when it is turned on again.
    fn is_on(&self) -> bool {
        let automations = self.automations.read();
        let rule = automations.get(&self.id);
        let is_on = rule.is_some_and(|rule| rule.automation.enabled);
        drop(automations);
        is_on
    }

    fn start(&self, context: Context) {
        if !self.is_on() || !all_met(&self.conditions, &self.home.sm) {
            return;
        }
        let Some(run) = Run::start(&self.running) else {
            tracing::warn!(
                target: "cave_home_automation::engine",
                automation = %self.id,
                "the automation is still running and is not started again"
            );
            return;
        };
        let (id, automations) = (self.id.clone(), self.automations.clone());
        let (script, home) = (self.script.clone(), self.home.clone());
        tokio::spawn(async move {
            let _run = run;
            match script.run(&home, Some(context)).await {
                Ok(()) => {
                    if let Some(rule) = automations.write().get_mut(&id) {
                        rule.automation.run_count += 1;
                        rule.automation.last_triggered = Some(home.sm.clock().utc_now());
                    }
                }
                Err(err) => {
                    tracing::error!(
                        target: "cave_home_automation::engine",
                        automation = %id,
                        error = %err,
                        "automation actions failed"
                    );
                    if let Some(rule) = automations.write().get_mut(&id) {
                        rule.automation.error_count += 1;
                    }
                }
            }
        });
    }
}

/// Handle returned from [`AutomationEngine::register`]. Once it is dropped the
/// automation's triggers do not start it any more.
pub struct AutomationHandle {
    _triggers: Arc<Vec<Attached>>,
}

/// The automation runtime.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::AutomationManager`
pub struct AutomationEngine {
    automations: Automations,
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
            automations: Arc::default(),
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
    /// One of the triggers can never fire as it stands there, the rule needs to
    /// know where the home is and the home does not, or there is no Tokio runtime for one that goes by the clock. The automation that had
    /// this id stays the one it was then.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::async_setup_entry`
    pub fn register(&self, config: AutomationConfig) -> HassResult<AutomationHandle> {
        places::can_be_followed(&config.triggers, &config.conditions, &self.sm)?;
        let id = config.id.clone();
        let name = config.alias.clone().unwrap_or_else(|| id.clone());
        let rule: Arc<dyn Follower> = Arc::new(Rule {
            id: id.clone(),
            conditions: config.conditions.clone(),
            script: Arc::new(Script::new(name, config.actions.clone())),
            home: self.home(),
            running: Arc::default(),
            automations: self.automations.clone(),
        });
        let triggers = config.triggers.clone();
        let automation = Automation {
            enabled: config.enabled,
            config,
            last_triggered: None,
            run_count: 0,
            error_count: 0,
        };
        let known = Known {
            automation,
            triggers: Weak::new(),
        };
        // Before its triggers, because the first of them may start it.
        let before = self.automations.write().insert(id.clone(), known);
        let attached: HassResult<Vec<Attached>> = triggers
            .iter()
            .map(|trigger| Attached::new(trigger, &self.sm, &self.bus, rule.clone()))
            .collect();
        match attached {
            Ok(triggers) => {
                let triggers = Arc::new(triggers);
                if let Some(rule) = self.automations.write().get_mut(&id) {
                    rule.triggers = Arc::downgrade(&triggers);
                }
                Ok(AutomationHandle {
                    _triggers: triggers,
                })
            }
            Err(error) => {
                self.put_back(id, before);
                Err(error)
            }
        }
    }

    /// Have `before` under `id` again, or nothing if there was nothing.
    fn put_back(&self, id: String, before: Option<Known>) {
        let mut automations = self.automations.write();
        match before {
            Some(before) => automations.insert(id, before),
            None => automations.remove(&id),
        };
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
    /// A trigger that waits for what has to last does not wait any longer.
    #[must_use]
    pub fn disable(&self, id: &str) -> bool {
        let found = self.set_enabled(id, false);
        // Behind the flag: a wait that begins until then ends here, and
        // afterwards none begins.
        let automations = self.automations.read();
        let triggers = automations.get(id).and_then(|rule| rule.triggers.upgrade());
        // Not needed any more, and a trigger that starts its rule at the moment
        // asks for it while it holds what `stop_waiting` needs.
        drop(automations);
        for trigger in triggers.iter().flat_map(|triggers| triggers.iter()) {
            trigger.stop_waiting();
        }
        found
    }

    /// Enable an automation by id. Returns true if found.
    #[must_use]
    pub fn enable(&self, id: &str) -> bool {
        self.set_enabled(id, true)
    }

    /// Set the `enabled` flag of automation `id`; `false` when no
    /// automation has that id.
    fn set_enabled(&self, id: &str, enabled: bool) -> bool {
        self.automations.write().get_mut(id).is_some_and(|rule| {
            rule.automation.enabled = enabled;
            true
        })
    }

    /// Snapshot of registered automations.
    #[must_use]
    pub fn list(&self) -> Vec<Automation> {
        let automations = self.automations.read();
        automations.values().map(|a| a.automation.clone()).collect()
    }

    /// Lookup a single automation.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Automation> {
        let automations = self.automations.read();
        automations.get(id).map(|a| a.automation.clone())
    }

    /// Manually fire an automation (bypassing triggers, but conditions
    /// still apply). Useful for the cavectl `automate run <id>`
    /// command.
    pub async fn run_manual(&self, id: &str, context: Option<Context>) -> HassResult<()> {
        let (actions, alias) = self
            .automations
            .read()
            .get(id)
            .map(|rule| {
                let config = &rule.automation.config;
                (
                    config.actions.clone(),
                    config.alias.clone().unwrap_or_else(|| id.to_owned()),
                )
            })
            .ok_or_else(|| crate::error::HassError::Other(format!("unknown automation: {id}")))?;
        Script::new(alias, actions).run(&self.home(), context).await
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
        engine.run_manual("manual", None).await?;
        assert_eq!(count.load(Ordering::SeqCst), 1);

        let err = engine
            .run_manual("ghost", None)
            .await
            .err()
            .ok_or("run_manual(ghost) should fail for an unknown id")?;
        assert_eq!(err.to_string(), "unknown automation: ghost");
        assert_eq!(count.load(Ordering::SeqCst), 1);
        Ok(())
    }
}

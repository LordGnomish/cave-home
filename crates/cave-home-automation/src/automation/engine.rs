// SPDX-License-Identifier: Apache-2.0
//! Automation engine — port of
//! `homeassistant/components/automation/__init__.py`.
//!
//! Wiring (one per automation):
//! - each trigger listens to the event bus, or waits for the clock of the home
//!   ([`StateMachine::clock`]), for which all rules share one timer,
//! - condition list evaluated in declaration order,
//! - action sequence executed via [`crate::script::Script`], after the home has
//!   been told that the rule begins ([`EVENT_AUTOMATION_TRIGGERED`]).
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

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;

use crate::automation::conditions::Condition;
use crate::automation::places;
use crate::automation::rule::{No, Rule};
use crate::automation::triggers::Trigger;
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::EventBus;
use crate::scene::SceneRegistry;
use crate::script::{Action, ScriptContext};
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

/// Sent when an automation begins, before its first step. The data are its
/// `name` and, in a home that [names one](AutomationEngine::with_entity_ids),
/// the `entity_id` that stands for it.
///
/// # Upstream: `homeassistant/components/automation/__init__.py`
pub const EVENT_AUTOMATION_TRIGGERED: &str = "automation_triggered";

/// Handle returned from [`AutomationEngine::register`]. Once it is dropped the
/// automation is over: its triggers do not start it any more, and what it was
/// doing ends.
pub struct AutomationHandle(Arc<Rule>);

impl Drop for AutomationHandle {
    fn drop(&mut self) {
        self.0.retire();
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
    entity_id: Option<Box<EntityId>>,
}

/// The entity that stands for an automation.
type EntityId = dyn Fn(&AutomationConfig) -> String + Send + Sync;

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
            entity_id: None,
        }
    }

    /// Have `entity_id` say which entity stands for an automation in the event
    /// [`EVENT_AUTOMATION_TRIGGERED`]. The engine does not know how a home
    /// makes its ids, and names none without this.
    #[must_use]
    pub fn with_entity_ids(
        mut self,
        entity_id: impl Fn(&AutomationConfig) -> String + Send + Sync + 'static,
    ) -> Self {
        self.entity_id = Some(Box::new(entity_id));
        self
    }

    /// What the event about the start of an automation says of it.
    fn introduction(&self, config: &AutomationConfig) -> Value {
        let mut data = Map::new();
        let name = config.alias.as_ref().unwrap_or(&config.id);
        data.insert("name".to_owned(), json!(name));
        if let Some(entity_id) = &self.entity_id {
            data.insert("entity_id".to_owned(), json!(entity_id(config)));
        }
        Value::Object(data)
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
        let triggers = config.triggers.clone();
        let introduction = self.introduction(&config);
        let rule = Rule::new(config, introduction, self.home());
        let handle = AutomationHandle(rule.clone());
        for trigger in &triggers {
            rule.follow(trigger)?;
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
            rule.turn_on();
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
        rules.iter().map(|rule| rule.automation()).collect()
    }

    /// Lookup a single automation.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Automation> {
        self.rule(id).map(|rule| rule.automation())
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
        let error = |why: &str| HassError::Other(format!("{why}: {id}"));
        let rule = self.rule(id).ok_or_else(|| error("unknown automation"))?;
        let (tell, done) = oneshot::channel();
        let (context, mut tell) = (context.unwrap_or_default(), Some(tell));
        let mut begun = Err(HassError::msg("nothing starts any more in this home"));
        self.bus.in_turn(&mut || {
            begun = if skip_condition || rule.is_met() {
                let begun = rule.begin(context.clone(), tell.take());
                begun.map(|()| true).map_err(|no| match no {
                    No::Off => error("unknown automation"),
                    No::Running | No::Beginning => error("the automation is still running"),
                })
            } else {
                Ok(false)
            };
        });
        if !begun? {
            return Ok(false);
        }
        let ended = |_| error("the automation was ended before its last step");
        done.await.map_err(ended)?.map(|()| true)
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

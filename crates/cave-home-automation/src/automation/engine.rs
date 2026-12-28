// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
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
//! A rule runs once at a time unless its [`Mode`](super::plan::Mode) says
//! something else: a trigger that reacts while the rule is still running, in a
//! delay for instance, does not start it again. A run ends before its last
//! step when the rule is turned off, or when its handle is dropped because it
//! is taken away or another one takes its place.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py`

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use minijinja::value::Value;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::automation::conditions::Condition;
use crate::automation::places;
use crate::automation::plan::Plan;
use crate::automation::rule::{No, Rule};
use crate::automation::services;
use crate::automation::triggers::Trigger;
use crate::automation::watch::Follower;
use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::EventBus;
use crate::scene::SceneRegistry;
use crate::script::{Action, ScriptContext};
use crate::service::ServiceRegistry;
use crate::state::StateMachine;
use crate::template::Variables;

/// YAML-equivalent declaration of a single automation rule.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::CONF_AUTOMATION`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationConfig {
    /// Stable id — what refers to this automation.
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
    /// Everything the rule says, if it says more than the lists can, or comes
    /// from a file. The engine goes by this alone then, and the lists name
    /// the simple parts of it for those who look through a rule. The lists next
    /// to a plan are not to be run: a condition may be missing in them. Whoever
    /// runs the steps asks the plan ([`Plan::whole_steps`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Box<Plan>>,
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
/// automation is over: its triggers do not start it any more, what it was
/// doing ends, and the entity that stood for it is gone.
pub struct AutomationHandle {
    rule: Arc<Rule>,
    shared: Weak<Shared>,
}

impl Drop for AutomationHandle {
    fn drop(&mut self) {
        self.rule.retire();
        if let Some(shared) = self.shared.upgrade() {
            shared.forget(&self.rule);
        }
    }
}

/// The automation runtime.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::AutomationManager`
pub struct AutomationEngine(Arc<Shared>);

/// What the engine shares with its handles and services.
pub(super) struct Shared {
    automations: RwLock<HashMap<String, Arc<Rule>>>,
    /// The rule each entity stands for.
    pub(super) entities: Mutex<HashMap<String, Arc<Rule>>>,
    sm: Arc<StateMachine>,
    pub(super) services: Arc<ServiceRegistry>,
    pub(super) bus: Arc<dyn EventBus>,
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
                &self
                    .0
                    .automations
                    .read()
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn rule(&self, id: &str) -> Option<Arc<Rule>> {
        self.automations.read().get(id).cloned()
    }

    /// The entity for the automation of `config`. If another one has the id
    /// already, this one gets a number behind it.
    fn entity_for(&self, config: &AutomationConfig) -> Option<String> {
        let wanted = self.entity_id.as_ref()?(config);
        // Asked for one id at a time: there can be thousands of rules.
        let is_free = |id: &String| {
            let holder = self.entities.lock().get(id).cloned();
            holder.is_none_or(|holder| holder.id() == config.id)
        };
        // One that takes the place of another keeps its entity.
        let before = self.rule(&config.id);
        let own = before.and_then(|rule| rule.entity_id().map(str::to_owned));
        let own = own.filter(|id| id.starts_with(&wanted) && is_free(id));
        own.or_else(|| {
            let numbered = (2..).map(|number| format!("{wanted}_{number}"));
            std::iter::once(wanted.clone())
                .chain(numbered)
                .find(is_free)
        })
    }

    /// Takes away the entity of `rule`, unless another one has its place.
    fn forget(&self, rule: &Arc<Rule>) {
        let Some(id) = rule.entity_id() else { return };
        let mut entities = self.entities.lock();
        let is_its = entities
            .get(id)
            .is_some_and(|holder| Arc::ptr_eq(holder, rule));
        if is_its {
            entities.remove(id);
        }
        drop(entities);
        if is_its {
            self.bus.in_turn(&mut || {
                self.sm.async_remove(id, None);
            });
        }
    }

    /// Runs `rule` once with these variables besides its own. See
    /// [`AutomationEngine::run_manual`].
    pub(super) async fn run_by_hand(
        &self,
        rule: &Arc<Rule>,
        context: Option<Context>,
        given: Variables,
        skip_condition: bool,
    ) -> HassResult<bool> {
        let id = rule.automation().config.id;
        let error = |why: &str| HassError::Other(format!("{why}: {id}"));
        let (tell, done) = oneshot::channel();
        let (context, mut tell) = (context.unwrap_or_default(), Some(tell));
        let mut begun = Err(HassError::msg("nothing starts any more in this home"));
        self.bus.in_turn(&mut || {
            let mut started = given.clone();
            let nobody = [("platform".to_owned(), Value::from(()))];
            let nobody: Value = nobody.into_iter().collect();
            started.entry("trigger".to_owned()).or_insert(nobody);
            let behind = self.sm.switched().behind_context(&self.sm, &context);
            if rule.is_behind_itself(&behind) {
                begun = Err(error("the automation triggers itself while it runs"));
                return;
            }
            let Some(variables) = rule.variables(started) else {
                begun = Err(error("a variable has no answer"));
                return;
            };
            begun = if skip_condition || rule.is_met(&variables) {
                let context = Context::with_links(None, Some(context.id.clone()));
                let begun = rule.begin(context, variables, tell.take(), &behind);
                begun.map(|()| true).map_err(|no| match no {
                    No::Off => error("unknown automation"),
                    No::Running | No::Beginning | No::Full => {
                        error("the automation is still running")
                    }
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
        Self(Arc::new(Shared {
            automations: RwLock::default(),
            entities: Mutex::default(),
            sm,
            services,
            bus,
            scenes,
            entity_id: None,
        }))
    }

    /// Have an entity stand for each automation, as in Home Assistant: its
    /// state says whether the automation is turned on, and its attributes when
    /// it began last (`last_triggered`), its `mode` and how many runs it has
    /// (`current`). `entity_id` says which one; if two get the same, the
    /// second has a number behind it. The entity is in the event
    /// [`EVENT_AUTOMATION_TRIGGERED`] as well, and in `this` for the templates
    /// of the rule. The engine does not know how a home makes its ids, and
    /// names none without this.
    #[must_use]
    pub fn with_entity_ids(
        mut self,
        entity_id: impl Fn(&AutomationConfig) -> String + Send + Sync + 'static,
    ) -> Self {
        // Nobody else has the engine before it is given away.
        if let Some(shared) = Arc::get_mut(&mut self.0) {
            shared.entity_id = Some(Box::new(entity_id));
        }
        self
    }

    /// Offer the services `automation.turn_on`, `turn_off`, `toggle` and
    /// `trigger` for the entities of the automations
    /// ([`with_entity_ids`](Self::with_entity_ids)).
    pub fn offer_services(&self) {
        services::register(&self.0);
    }

    /// Register an automation; returns an [`AutomationHandle`] whose
    /// `Drop` unsubscribes the triggers.
    ///
    /// # Errors
    /// One of the triggers can never fire as it stands there, the rule needs to
    /// know where the home is and the home does not, or there is no Tokio
    /// runtime for one that goes by the clock. The automation that had
    /// this id stays the one it was then.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py::async_setup_entry`
    pub fn register(&self, config: AutomationConfig) -> HassResult<AutomationHandle> {
        let shared = &self.0;
        if config.plan.is_none() {
            config.triggers.iter().try_for_each(Trigger::check)?;
        }
        let of_lists = || Plan::of_lists(&config.triggers, &config.conditions, &config.actions);
        let plan = config.plan.as_deref().cloned().unwrap_or_else(of_lists);
        places::can_be_followed(&plan, &shared.sm)?;
        let id = config.id.clone();
        let entity_id = shared.entity_for(&config);
        let rule = Rule::new(config, entity_id.clone(), self.home());
        let mut handle = AutomationHandle {
            rule: rule.clone(),
            shared: Weak::new(),
        };
        // Its state is there before its triggers look at the home, and not if
        // one of them cannot be.
        let before = entity_id
            .as_ref()
            .and_then(|id| shared.entities.lock().insert(id.clone(), rule.clone()));
        rule.show();
        if let Err(error) = rule.follow() {
            if let Some(entity_id) = &entity_id {
                match before {
                    Some(before) => {
                        shared
                            .entities
                            .lock()
                            .insert(entity_id.clone(), before.clone());
                        before.show();
                    }
                    None => shared.forget(&rule),
                }
            }
            return Err(error);
        }
        handle.shared = Arc::downgrade(shared);
        let before = shared.automations.write().insert(id, rule);
        drop(before);
        Ok(handle)
    }

    /// What the actions of an automation need.
    fn home(&self) -> ScriptContext {
        let shared = &self.0;
        ScriptContext::new(
            shared.sm.clone(),
            shared.services.clone(),
            shared.bus.clone(),
            shared.scenes.clone(),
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
        let rule = self.0.rule(id);
        rule.is_some_and(|rule| {
            rule.turn_off(false);
            true
        })
    }

    /// Enable an automation by id. Returns true if found.
    #[must_use]
    pub fn enable(&self, id: &str) -> bool {
        let rule = self.0.rule(id);
        rule.is_some_and(|rule| {
            rule.turn_on();
            true
        })
    }

    /// Snapshot of registered automations.
    #[must_use]
    pub fn list(&self) -> Vec<Automation> {
        let rules: Vec<Arc<Rule>> = self.0.automations.read().values().cloned().collect();
        rules.iter().map(|rule| rule.automation()).collect()
    }

    /// Lookup a single automation.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Automation> {
        self.0.rule(id).map(|rule| rule.automation())
    }

    /// Whether one of the automations is at work.
    #[must_use]
    pub fn is_at_work(&self) -> bool {
        self.0
            .automations
            .read()
            .values()
            .any(|rule| rule.is_at_work())
    }

    /// Ends what all automations are doing. They can begin again.
    pub fn end_runs(&self) {
        let rules: Vec<Arc<Rule>> = self.0.automations.read().values().cloned().collect();
        for rule in rules {
            rule.end_runs();
        }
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
    /// There is no such automation, it is at work already and cannot begin once
    /// more, a step has failed, somebody has ended it, or the home has stopped.
    ///
    /// # Upstream: `homeassistant/components/automation/__init__.py::async_trigger`
    pub async fn run_manual(
        &self,
        id: &str,
        context: Option<Context>,
        skip_condition: bool,
    ) -> HassResult<bool> {
        let unknown = || HassError::Other(format!("unknown automation: {id}"));
        let rule = self.0.rule(id).ok_or_else(unknown)?;
        let given = Variables::new();
        self.0
            .run_by_hand(&rule, context, given, skip_condition)
            .await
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
            plan: None,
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
            plan: None,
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
            plan: None,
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
            plan: None,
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
            plan: None,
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

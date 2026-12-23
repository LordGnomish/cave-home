// SPDX-License-Identifier: Apache-2.0
//! A home for the tests: states, an engine, and actions that write down how
//! they were called.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cave_home_automation::automation::{
    Action, AutomationConfig, AutomationEngine, AutomationHandle, Condition, Trigger,
};
use cave_home_automation::clock::{Clock, TestClock};
use cave_home_automation::event_bus::{FilterFn, ListenerFn};
use cave_home_automation::scene::SceneRegistry;
use cave_home_automation::script::ScriptContext;
use cave_home_automation::service::service_handler;
use cave_home_automation::{
    Context, Event, EventBus, EventOrigin, InMemoryEventBus, ListenerHandle, ServiceRegistry,
    StateMachine, SupportsResponse,
};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

/// No action was called.
pub const NOTHING: [&str; 0] = [];

/// One call of an action: its name and the data it came with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub action: String,
    pub data: Value,
}

pub struct Home {
    pub states: Arc<StateMachine>,
    pub engine: Arc<AutomationEngine>,
    pub services: Arc<ServiceRegistry>,
    bus: Arc<dyn EventBus>,
    write: UnboundedSender<Option<Call>>,
    calls: UnboundedReceiver<Option<Call>>,
    /// When each of them was made, by the clock of the home.
    moments: Arc<Mutex<Vec<OffsetDateTime>>>,
    rules: Vec<AutomationHandle>,
}

impl Home {
    /// A home whose `actions` (`light.turn_on`) write down their calls.
    pub fn with(actions: &[&str]) -> Result<Self, Box<dyn std::error::Error>> {
        Self::by(Clock::system(), actions)
    }

    /// The same home in `zone`, where it is `start`. Its clock goes on when
    /// the test [waits](Self::wait).
    pub fn at(
        start: OffsetDateTime,
        zone: &str,
        actions: &[&str],
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::by(TestClock::at(start).clock().in_zone(zone)?, actions)
    }

    /// The same home by the clock `clock`.
    pub fn by(clock: Clock, actions: &[&str]) -> Result<Self, Box<dyn std::error::Error>> {
        Self::on(Arc::new(InMemoryEventBus::new()), clock, actions)
    }

    /// The same home on the bus `bus`.
    pub fn on(
        bus: Arc<dyn EventBus>,
        clock: Clock,
        actions: &[&str],
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let states = Arc::new(StateMachine::with_clock(bus.clone(), clock));
        let services = Arc::new(ServiceRegistry::new(bus.clone()));
        let engine = Arc::new(AutomationEngine::new(
            states.clone(),
            services.clone(),
            bus.clone(),
            Arc::new(SceneRegistry::new()),
        ));
        let (write, calls) = unbounded_channel();
        let home = Self {
            states,
            engine,
            services,
            bus,
            write,
            calls,
            moments: Arc::default(),
            rules: Vec::new(),
        };
        for action in actions {
            let (domain, service) = action.split_once('.').ok_or("an action has a dot")?;
            let write = home.write.clone();
            let (moments, clock) = (home.moments.clone(), home.states.clock().clone());
            let handler = service_handler(move |call| {
                let write = write.clone();
                moments
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(clock.now());
                async move {
                    let call = Call {
                        action: format!("{}.{}", call.domain, call.service),
                        data: call.data,
                    };
                    let _ = write.send(Some(call));
                    Ok(None)
                }
            });
            home.services
                .register(domain, service, handler, None, SupportsResponse::None);
        }
        Ok(home)
    }

    /// The same home with an entity for each rule, and the actions for these.
    pub fn with_entities(mut self) -> Self {
        let name = |rule: &AutomationConfig| {
            let name = rule.alias.as_ref().unwrap_or(&rule.id).to_lowercase();
            let letter = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
            let name: String = name.chars().map(letter).collect();
            format!("automation.{name}")
        };
        let engine = AutomationEngine::new(
            self.states.clone(),
            self.services.clone(),
            self.bus.clone(),
            Arc::new(SceneRegistry::new()),
        );
        self.engine = Arc::new(engine.with_entity_ids(name));
        self.engine.offer_services();
        self
    }

    pub fn add(&mut self, rule: AutomationConfig) -> TestResult {
        self.rules.push(self.engine.register(rule)?);
        Ok(())
    }

    pub fn set(&self, entity_id: &str, state: &str) -> TestResult {
        self.set_with(entity_id, state, &[])
    }

    pub fn set_with(
        &self,
        entity_id: &str,
        state: &str,
        attributes: &[(&str, Value)],
    ) -> TestResult {
        let attributes: BTreeMap<String, Value> = attributes
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        self.states
            .async_set(entity_id, state, attributes, false, None)?;
        Ok(())
    }

    pub fn send(&self, event_type: &str, data: Value) {
        self.bus
            .fire_parts(event_type, data, EventOrigin::Local, Context::new());
    }

    /// The same event without data, with somebody behind it.
    pub fn send_as(&self, event_type: &str, context: Context) {
        self.bus
            .fire_parts(event_type, Value::Null, EventOrigin::Local, context);
    }

    /// Waits for `seconds`, in a test whose time stands still: they pass at
    /// once, with everything that happens in them.
    pub async fn wait(&self, seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }

    /// The same, and when actions were called in this time, the end of it
    /// included: `2027-03-28 03:00:00 +02:00`.
    pub async fn moments(&mut self, seconds: u64) -> Vec<String> {
        self.wait(seconds).await;
        // What happens at the last moment of all has its turn as well.
        tokio::time::sleep(Duration::from_millis(1)).await;
        while self.calls.try_recv().is_ok() {}
        let mut moments = self.moments.lock().unwrap_or_else(PoisonError::into_inner);
        moments.drain(..).map(shown).collect()
    }

    /// The ids of the contexts that the actions called from now on follow, for
    /// as long as the handle is held.
    pub fn contexts(&self) -> (ListenerHandle, UnboundedReceiver<String>) {
        let (write, contexts) = unbounded_channel();
        let listening = self.listen("call_service", move |event| {
            let _ = write.send(event.context.parent_id.clone().unwrap_or_default());
        });
        (listening, contexts)
    }

    /// Calls `note` for every event of this kind, for as long as the handle is
    /// held.
    pub fn listen(
        &self,
        event_type: &str,
        note: impl Fn(&Event) + Send + Sync + 'static,
    ) -> ListenerHandle {
        self.bus.async_listen_dyn(event_type, Arc::new(note))
    }

    /// Writes down every call of an action from now on, also of one that is
    /// not there or fails.
    pub fn heard_calls(&self) -> Heard {
        let calls = Arc::<Mutex<Vec<(OffsetDateTime, String, Value)>>>::default();
        let (list, clock) = (calls.clone(), self.states.clock().clone());
        let listening = self.listen("call_service", move |event| {
            let text = |name: &str| event.data[name].as_str().unwrap_or_default();
            let name = format!("{}.{}", text("domain"), text("service"));
            let data = event.data["service_data"].clone();
            let mut calls = list.lock().unwrap_or_else(PoisonError::into_inner);
            calls.push((clock.now(), name, data));
        });
        Heard {
            calls,
            _listening: listening,
        }
    }

    /// What a script needs of the home.
    pub fn script_home(&self) -> ScriptContext {
        let (states, services) = (self.states.clone(), self.services.clone());
        ScriptContext::new(states, services, self.bus(), Arc::default())
    }

    pub fn bus(&self) -> Arc<dyn EventBus> {
        self.bus.clone()
    }

    /// Takes the rule that was added first out of the home.
    pub fn remove_first(&mut self) {
        drop(self.rules.remove(0));
    }

    /// The same for the one that was added last.
    pub fn remove_last(&mut self) {
        drop(self.rules.pop());
    }

    /// The calls since the last time, without those that still wait for
    /// something. The tasks of the runtime of a test take turns, so a task
    /// that starts now is reached after the rules that have started before.
    pub async fn calls(&mut self) -> Vec<Call> {
        let write = self.write.clone();
        tokio::spawn(async move { write.send(None) });
        let mut calls = Vec::new();
        while let Some(Some(call)) = self.calls.recv().await {
            calls.push(call);
        }
        let mut moments = self.moments.lock().unwrap_or_else(PoisonError::into_inner);
        moments.clear();
        drop(moments);
        calls
    }

    /// The names of the actions called since the last time.
    pub async fn called(&mut self) -> Vec<String> {
        self.calls()
            .await
            .into_iter()
            .map(|call| call.action)
            .collect()
    }

    /// Waits for the next call. With the clock of a test that is stopped,
    /// the time a rule waits passes at once.
    pub async fn next_call(&mut self) -> Option<Call> {
        self.calls.recv().await.flatten()
    }
}

/// The calls of actions since somebody began to listen.
pub struct Heard {
    calls: Arc<Mutex<Vec<(OffsetDateTime, String, Value)>>>,
    _listening: ListenerHandle,
}

impl Heard {
    pub fn calls(&self) -> Vec<(OffsetDateTime, String, Value)> {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *calls)
    }
}

/// A bus that says whose turn it is: it counts the turns, and gives none while
/// it is shut.
#[derive(Debug, Default)]
pub struct Shop {
    events: InMemoryEventBus,
    pub is_shut: AtomicBool,
    pub turns: AtomicUsize,
}

impl EventBus for Shop {
    fn fire(&self, event: Event) {
        self.events.fire(event);
    }

    fn async_listen_dyn(&self, event_type: &str, listener: ListenerFn) -> ListenerHandle {
        self.events.async_listen_dyn(event_type, listener)
    }

    fn async_listen_filtered(
        &self,
        event_type: &str,
        listener: ListenerFn,
        filter: FilterFn,
    ) -> ListenerHandle {
        self.events
            .async_listen_filtered(event_type, listener, filter)
    }

    fn async_listen_once_dyn(&self, event_type: &str, listener: ListenerFn) -> ListenerHandle {
        self.events.async_listen_once_dyn(event_type, listener)
    }

    fn async_listeners(&self) -> Vec<(String, usize)> {
        self.events.async_listeners()
    }

    fn in_turn(&self, step: &mut dyn FnMut()) {
        if !self.is_shut.load(Ordering::SeqCst) {
            self.turns.fetch_add(1, Ordering::SeqCst);
            step();
        }
    }
}

type Step = Box<dyn FnOnce() + Send>;

/// A bus on which somebody else can have the turn just before the next one.
#[derive(Default)]
pub struct Before {
    events: InMemoryEventBus,
    step: Mutex<Option<Step>>,
}

impl std::fmt::Debug for Before {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Before").finish_non_exhaustive()
    }
}

impl Before {
    pub fn once(&self, step: impl FnOnce() + Send + 'static) {
        let mut next = self.step.lock().unwrap_or_else(PoisonError::into_inner);
        *next = Some(Box::new(step));
    }
}

impl EventBus for Before {
    fn fire(&self, event: Event) {
        self.events.fire(event);
    }

    fn async_listen_dyn(&self, event_type: &str, listener: ListenerFn) -> ListenerHandle {
        self.events.async_listen_dyn(event_type, listener)
    }

    fn async_listen_filtered(
        &self,
        event_type: &str,
        listener: ListenerFn,
        filter: FilterFn,
    ) -> ListenerHandle {
        self.events
            .async_listen_filtered(event_type, listener, filter)
    }

    fn async_listen_once_dyn(&self, event_type: &str, listener: ListenerFn) -> ListenerHandle {
        self.events.async_listen_once_dyn(event_type, listener)
    }

    fn async_listeners(&self) -> Vec<(String, usize)> {
        self.events.async_listeners()
    }

    fn in_turn(&self, step: &mut dyn FnMut()) {
        let mut next = self.step.lock().unwrap_or_else(PoisonError::into_inner);
        let first = next.take();
        drop(next);
        if let Some(first) = first {
            first();
        }
        step();
    }
}

/// `moment` as a clock shows it, to the second.
fn shown(moment: OffsetDateTime) -> String {
    let (hours, minutes, _) = moment.offset().as_hms();
    format!(
        "{} {:02}:{:02}:{:02} {hours:+03}:{:02}",
        moment.date(),
        moment.hour(),
        moment.minute(),
        moment.second(),
        minutes.abs()
    )
}

/// A trigger for the moment `entity_id` goes on.
pub fn becomes_on(entity_id: &str) -> Trigger {
    Trigger::State {
        entity_id: entity_id.into(),
        from: None,
        to: Some("on".into()),
    }
}

/// A rule without an alias.
pub fn rule(
    id: &str,
    triggers: Vec<Trigger>,
    conditions: Vec<Condition>,
    actions: Vec<Action>,
) -> AutomationConfig {
    AutomationConfig {
        id: id.into(),
        alias: None,
        triggers,
        conditions,
        actions,
        enabled: true,
        plan: None,
    }
}

/// The step that calls `domain.service`.
pub fn call(domain: &str, service: &str) -> Action {
    Action::Service {
        domain: domain.into(),
        service: service.into(),
        data: serde_json::json!({}),
    }
}

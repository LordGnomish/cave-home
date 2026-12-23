// SPDX-License-Identifier: Apache-2.0
//! The event bus of the home.

use cave_home_automation::event_bus::{EVENT_CALL_SERVICE, FilterFn, ListenerFn};
use cave_home_automation::{Event, EventBus, InMemoryEventBus, ListenerHandle};
use parking_lot::ReentrantMutex;
use serde_json::{Value, json};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use tokio::runtime::Handle;

/// The bus of cave-home-automation, for listeners that start tasks: those run
/// on the home's own runtime.
///
/// A listener runs on the thread that fires the event. The automation engine
/// starts the actions of a rule from there with `tokio::spawn`. Without this
/// they would run on the runtime of whoever reports a state, and end with that
/// or not at all, and a thread without a runtime could not report. Here every
/// task goes to the runtime of the home and ends with it
/// ([`Home::stop`](crate::Home::stop)).
///
/// A listener with a mistake in it ends nobody else: neither whoever has fired
/// the event, an adapter that has reported a state say, nor the listeners behind
/// it (`async_fire_internal`, `core.py`).
///
/// Whoever hears of a call does not hear the code that somebody has typed for it:
/// that is for the lock or the alarm alone. In Home Assistant it stands in the
/// event.
#[derive(Debug)]
pub struct HomeBus {
    events: InMemoryEventBus,
    runtime: Handle,
    /// See [`Inner::turn`](crate::home::Inner::turn).
    running: Arc<ReentrantMutex<Cell<bool>>>,
}

impl HomeBus {
    pub fn new(runtime: Handle, running: Arc<ReentrantMutex<Cell<bool>>>) -> Self {
        Self {
            events: InMemoryEventBus::new(),
            runtime,
            running,
        }
    }
}

impl EventBus for HomeBus {
    fn fire(&self, mut event: Event) {
        if event.event_type == EVENT_CALL_SERVICE {
            hide_code(&mut event.data);
        }
        let _entered = self.runtime.enter();
        self.events.fire(event);
    }

    /// A timer of the engine waits for its turn to change something, like
    /// everybody else, and has none any more once the home has stopped.
    fn in_turn(&self, step: &mut dyn FnMut()) {
        let running = self.running.lock();
        if running.get() {
            step();
        }
    }

    fn async_listen_dyn(&self, event_type: &str, listener: ListenerFn) -> ListenerHandle {
        let listener = without_mistakes(listener);
        self.events.async_listen_dyn(event_type, listener)
    }

    fn async_listen_filtered(
        &self,
        event_type: &str,
        listener: ListenerFn,
        filter: FilterFn,
    ) -> ListenerHandle {
        let listener = without_mistakes(listener);
        let filter = Arc::new(move |event: &Event| guarded(event, || filter(event)));
        self.events
            .async_listen_filtered(event_type, listener, filter)
    }

    fn async_listen_once_dyn(&self, event_type: &str, listener: ListenerFn) -> ListenerHandle {
        let listener = without_mistakes(listener);
        self.events.async_listen_once_dyn(event_type, listener)
    }

    fn async_listeners(&self) -> Vec<(String, usize)> {
        self.events.async_listeners()
    }
}

/// Take the code out of `call`, the data of the event of a call.
fn hide_code(call: &mut Value) {
    if let Some(code) = call.pointer_mut("/service_data/code") {
        *code = json!("***");
    }
}

/// `listener`, whose mistakes are its own.
fn without_mistakes(listener: ListenerFn) -> ListenerFn {
    Arc::new(move |event| guarded(event, || listener(event)))
}

/// What a listener makes of `event`, or nothing if there is a mistake in it.
fn guarded<T: Default>(event: &Event, hear: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(hear)).unwrap_or_else(|_| {
        tracing::error!(
            target: "cave_home_hub",
            "a part of your home has failed when it heard of `{}`, and goes on with the next one",
            event.event_type
        );
        T::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use tokio::runtime::Builder;

    /// While a timer does something nobody else changes anything, and in a home
    /// that has stopped it does nothing.
    #[test]
    fn a_timer_takes_its_turn() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = Builder::new_current_thread().build()?;
        let running = Arc::new(ReentrantMutex::new(Cell::new(true)));
        let bus = HomeBus::new(runtime.handle().clone(), running.clone());
        let mut steps = Vec::new();
        bus.in_turn(&mut || {
            let turn = running.clone();
            let is_free = thread::spawn(move || turn.try_lock().is_some()).join();
            steps.push(is_free.ok());
        });
        assert_eq!(steps, [Some(false)]);
        running.lock().set(false);
        bus.in_turn(&mut || steps.push(None));
        assert_eq!(steps.len(), 1);
        Ok(())
    }
}

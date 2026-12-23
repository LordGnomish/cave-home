// SPDX-License-Identifier: Apache-2.0
//! The event bus of the home.

use cave_home_automation::event_bus::{FilterFn, ListenerFn};
use cave_home_automation::{Event, EventBus, InMemoryEventBus, ListenerHandle};
use parking_lot::ReentrantMutex;
use std::cell::Cell;
use std::sync::Arc;
use tokio::runtime::Handle;

/// The bus of cave-home-automation, for listeners that start tasks: those run
/// on the home's own runtime.
///
/// A listener runs on the thread that fires the event. The automation engine
/// starts the actions of a rule from there with `tokio::spawn` and keeps no
/// hold of them. Without this they would run on the runtime of whoever reports
/// a state, where nobody could end them, and a thread without a runtime could
/// not report at all. Here every task goes to the runtime of the home and ends
/// with it ([`Home::stop`](crate::Home::stop)).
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
    fn fire(&self, event: Event) {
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

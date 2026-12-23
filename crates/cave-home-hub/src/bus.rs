// SPDX-License-Identifier: Apache-2.0
//! The event bus of the home.

use cave_home_automation::event_bus::{FilterFn, ListenerFn};
use cave_home_automation::{Event, EventBus, InMemoryEventBus, ListenerHandle};
use tokio::runtime::Handle;

/// The bus of cave-home-automation, whose listeners run on the home's own
/// runtime.
///
/// The automation engine starts the actions of a rule with `tokio::spawn` from
/// within a listener and keeps no hold of them. Such a task belongs to the
/// runtime of the thread that fires the event: without this it would be that
/// of whoever reports a state, where nobody could end it, and a thread without
/// a runtime could not report at all. Here every task goes to the runtime of
/// the home and ends with it ([`Home::stop`](crate::Home::stop)).
#[derive(Debug)]
pub struct HomeBus {
    events: InMemoryEventBus,
    runtime: Handle,
}

impl HomeBus {
    pub fn new(runtime: Handle) -> Self {
        Self {
            events: InMemoryEventBus::new(),
            runtime,
        }
    }
}

impl EventBus for HomeBus {
    fn fire(&self, event: Event) {
        let _entered = self.runtime.enter();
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
}

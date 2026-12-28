// SPDX-License-Identifier: Apache-2.0
//! Which rule or script a call is of, for the lines in the log about it: several
//! of them switch the same lamp.

use cave_home_automation::{Context, Event, EventBus, ListenerHandle};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;

/// The runs that are remembered, the latest ones. One that has waited for longer
/// than so many others began has no name any more.
const REMEMBERED: usize = 200;

/// The events that tell of the begin of a run, and what a person calls the kind.
const BEGINS: [(&str, &str); 2] = [
    ("automation_triggered", "the rule"),
    ("script_started", "the script"),
];

/// The id of the context of each run, and what a person calls it.
type Runs = Arc<Mutex<VecDeque<(String, String)>>>;

/// Hears who begins.
pub struct Callers {
    runs: Runs,
    listening: Mutex<Vec<ListenerHandle>>,
}

impl Callers {
    pub fn on(bus: &Arc<dyn EventBus>) -> Self {
        let runs = Runs::default();
        let listening = BEGINS.map(|(event_type, kind)| {
            let runs = runs.clone();
            let note = move |event: &Event| note(&runs, kind, event);
            bus.async_listen_dyn(event_type, Arc::new(note))
        });
        Self {
            runs,
            listening: Mutex::new(listening.into()),
        }
    }

    /// The home stops, and nobody begins any more.
    pub fn end(&self) {
        self.listening.lock().clear();
    }

    /// The call of `domain.service` with `context` as a person reads it: with the
    /// kind and the name of the run, if it is of one.
    pub fn call(&self, domain: &str, service: &str, context: &Context) -> String {
        let is_it = |(id, _): &&(String, String)| *id == context.id;
        let name = self.runs.lock().iter().rev().find(is_it).cloned();
        name.map_or_else(
            || format!("{domain}.{service}"),
            |(_, name)| format!("{domain}.{service} in {name}"),
        )
    }
}

fn note(runs: &Runs, kind: &str, event: &Event) {
    let Some(name) = event.data.get("name").and_then(|name| name.as_str()) else {
        return;
    };
    let run = (event.context.id.clone(), format!("{kind} `{name}`"));
    let mut runs = runs.lock();
    if runs.len() >= REMEMBERED {
        runs.pop_front();
    }
    runs.push_back(run);
    drop(runs);
}

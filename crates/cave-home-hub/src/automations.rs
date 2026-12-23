// SPDX-License-Identifier: Apache-2.0
//! The automations of the home, which the engine of cave-home-automation runs.

use crate::Refused;
use crate::home::Inner;
use cave_home_automation::automation::{Automation, AutomationConfig, Trigger};

/// The automations of the home ([`Home::automations`](crate::Home::automations)).
///
/// The home holds them: an automation works until it is removed or the home
/// stops. They are not kept for the next start.
#[derive(Clone, Copy)]
pub struct Automations<'a>(pub(crate) &'a Inner);

impl Automations<'_> {
    /// Have the home do what `config` says, in the place of an automation with
    /// the same id if there is one.
    ///
    /// # Errors
    /// [`Refused::Trigger`]: nothing in the home would ever start it that way.
    /// [`Refused::Automation`]: the engine does not take it.
    pub fn add(&self, config: AutomationConfig) -> Result<(), Refused> {
        let _turn = self.0.turn()?;
        if let Some(platform) = config.triggers.iter().find_map(never) {
            return Err(Refused::Trigger(platform));
        }
        let id = config.id.clone();
        // The timer of a rule by the clock runs in the home.
        let _entered = self.0.tasks.enter();
        let handle = self
            .0
            .engine
            .register(config)
            .map_err(|error| Refused::Automation(error.to_string()))?;
        // The one before ends here. No state has changed since the new one
        // began, and no timer has had its turn, so nothing starts both.
        let before = self.0.rules.lock().insert(id, handle);
        drop(before);
        Ok(())
    }

    /// Remove the automation `id`. Returns whether there was one. What it is
    /// doing ends in the middle, as when it is [replaced](Self::add) or
    /// [turned off](Self::set_enabled): there is no step after the one it is
    /// at.
    #[must_use]
    pub fn remove(&self, id: &str) -> bool {
        // With the turn it is not started any more once this has returned.
        let Ok(_turn) = self.0.turn() else {
            return false;
        };
        let removed = self.0.rules.lock().remove(id);
        removed.is_some()
    }

    /// Have the automation `id` work or pause. Returns whether there is one.
    /// One that is paused does not go on with what it was doing, and begins
    /// with its first step again afterwards.
    #[must_use]
    pub fn set_enabled(&self, id: &str, enabled: bool) -> bool {
        let Ok(_turn) = self.0.turn() else {
            return false;
        };
        if self.get(id).is_none() {
            return false;
        }
        if enabled {
            self.0.engine.enable(id)
        } else {
            self.0.engine.disable(id)
        }
    }

    /// The automation `id`, with when it ran last and how often.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Automation> {
        // The engine keeps those that are removed, so it is asked only for
        // those the home holds.
        let is_there = self.0.rules.lock().contains_key(id);
        is_there.then(|| self.0.engine.get(id)).flatten()
    }

    /// All of them, in the order of their ids.
    #[must_use]
    pub fn list(&self) -> Vec<Automation> {
        let mut ids: Vec<String> = self.0.rules.lock().keys().cloned().collect();
        ids.sort();
        ids.iter().filter_map(|id| self.0.engine.get(id)).collect()
    }
}

/// The name of `trigger` if nothing in the home fires it: the engine leaves it
/// to others to say that the home starts or stops.
const fn never(trigger: &Trigger) -> Option<&'static str> {
    match trigger {
        Trigger::Homeassistant { .. } => Some("homeassistant"),
        _ => None,
    }
}

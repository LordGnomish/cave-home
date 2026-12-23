// SPDX-License-Identifier: Apache-2.0
//! The automations of the home, which the engine of cave-home-automation runs.

use crate::home::Inner;
use crate::{Home, Refused};
use cave_home_automation::automation::{Automation, AutomationConfig, Trigger};
use cave_home_automation::service::service_handler;
use cave_home_automation::{HassError, SupportsResponse};
use std::sync::Arc;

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

/// What finds the rules of the home once more, or says why it does not.
type Source = dyn Fn() -> Result<Vec<AutomationConfig>, String> + Send + Sync;

impl Home {
    /// Offer the service `automation.reload`, which has the home follow what
    /// `source` finds then: the rules in a file, say. It may wait for the disk.
    ///
    /// A rule that is as before goes on with what it is doing. The others begin
    /// again, come or go. If `source` finds a mistake or the home does not take
    /// one of the rules, whoever has called the service is told, and the home
    /// goes on as before.
    pub fn reload_automations_from(
        &self,
        source: impl Fn() -> Result<Vec<AutomationConfig>, String> + Send + Sync + 'static,
    ) {
        let (home, source): (_, Arc<Source>) = (Arc::downgrade(&self.inner), Arc::new(source));
        let reload = service_handler(move |_| {
            let (home, source) = (home.clone(), source.clone());
            async move {
                let rules = tokio::task::spawn_blocking(move || source()).await;
                let rules = rules.map_err(|error| HassError::msg(error.to_string()))?;
                let rules = rules.map_err(HassError::msg)?;
                let home = home.upgrade().ok_or(Refused::Stopped);
                home.and_then(|home| Automations(&home).replace(rules))
                    .map_err(|refused| HassError::msg(refused.to_string()))?;
                Ok(None)
            }
        });
        let services = self.services();
        services.register("automation", "reload", reload, None, SupportsResponse::None);
    }
}

impl Automations<'_> {
    /// Have the home follow `rules` and no others, or go on as before.
    fn replace(&self, rules: Vec<AutomationConfig>) -> Result<(), Refused> {
        let _turn = self.0.turn()?;
        let before = self.list();
        let ids: Vec<String> = rules.iter().map(|rule| rule.id.clone()).collect();
        let is_new = |rule: &AutomationConfig| !before.iter().any(|old| is_same(&old.config, rule));
        let new: Vec<AutomationConfig> = rules.into_iter().filter(is_new).collect();
        // Those that go leave their names to those that come.
        let is_gone = |old: &&Automation| !ids.contains(&old.config.id);
        let gone = before.iter().filter(is_gone);
        let gone: Vec<&Automation> = gone.filter(|old| self.remove(&old.config.id)).collect();
        let mut added: Vec<String> = Vec::new();
        for rule in new {
            let id = rule.id.clone();
            if let Err(refused) = self.add(rule) {
                for id in &added {
                    let _ = self.remove(id);
                }
                let is_replaced = |old: &&Automation| added.contains(&old.config.id);
                for old in before.iter().filter(is_replaced).chain(gone) {
                    self.add(old.config.clone())?;
                    let _ = self.set_enabled(&old.config.id, old.enabled);
                }
                return Err(refused);
            }
            added.push(id);
        }
        Ok(())
    }
}

/// Whether the two rules say the same.
fn is_same(a: &AutomationConfig, b: &AutomationConfig) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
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

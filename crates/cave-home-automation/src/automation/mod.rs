// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Automation engine — port of
//! `homeassistant/components/automation/__init__.py` plus the
//! associated triggers / conditions / actions modules.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/automation/__init__.py`

pub(crate) mod cause;
pub(crate) mod checks;
pub(crate) mod circles;
pub mod conditions;
pub mod engine;
mod lists;
pub mod places;
pub mod plan;
pub(crate) mod rule;
mod services;
pub mod triggers;
pub(crate) mod watch;

pub use conditions::Condition;
pub use engine::{
    Automation, AutomationConfig, AutomationEngine, AutomationHandle, EVENT_AUTOMATION_TRIGGERED,
};
pub use plan::Plan;
pub use triggers::Trigger;

// Re-export script Action so the prelude is complete.
pub use crate::script::Action;

// What a trigger and a condition name.
pub use crate::clock::Weekday;

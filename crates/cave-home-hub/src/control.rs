// SPDX-License-Identifier: Apache-2.0
//! What the home asks of a device.

use futures::future::BoxFuture;
use std::num::NonZeroU8;
use thiserror::Error;

/// The way from the home to one thing a device does. The adapter of a device
/// family has one for each entity it adds
/// ([`Home::add_entity`](crate::Home::add_entity)).
pub trait Control: Send + Sync {
    /// Ask the device for `command`.
    ///
    /// It is done when the device has been asked, not when it has obeyed: the
    /// home believes only what the device then reports
    /// ([`Home::report`](crate::Home::report)). The future may be dropped where
    /// it is: when the home stops while an automation asks, or when somebody
    /// else who asks does not wait any longer.
    ///
    /// # Errors
    /// The device was not asked. The error is that of the service call.
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>>;
}

/// What a device can be asked for.
///
/// There is no toggle: the home decides by the state it knows, as Home
/// Assistant does (`ToggleEntity.async_toggle`, `helpers/entity.py`, release
/// 2026.5.2). A new command is a new case for every adapter to decide on,
/// which is why this can be matched without a wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Switch it on.
    TurnOn {
        /// How bright, from 1 to 255, or as the device likes. What cannot be
        /// dimmed switches on and takes no notice of it, as in Home Assistant
        /// (`filter_turn_on_params`, `components/light/__init__.py`).
        brightness: Option<NonZeroU8>,
    },
    /// Switch it off.
    TurnOff,
}

/// Why a device was not asked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ControlError {
    /// It has no such function.
    #[error("the device cannot do that")]
    NotSupported,
    /// There is no way to it at the moment, for this reason.
    #[error("the device cannot be reached: {0}")]
    Unreachable(String),
}

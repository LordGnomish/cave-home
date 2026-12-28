// SPDX-License-Identifier: Apache-2.0
//! The way from the home to a device.

use crate::Command;
use futures::future::BoxFuture;
use thiserror::Error;

/// The way from the home to one thing a device does. The adapter of a device
/// family has one for each entity it adds ([`Home::add`](crate::Home::add)).
///
/// It is dropped when the entity is removed or added again, and when the home
/// stops. It may wait then for a thread of the adapter, and that one may still
/// have something to report.
pub trait Control: Send + Sync {
    /// Ask the device for `command`.
    ///
    /// It is done when the device has been asked, not when it has obeyed: the
    /// home believes only what the device then reports
    /// ([`OwnEntity::report`](crate::OwnEntity::report)). The future may be
    /// dropped where it is: when the home stops while an automation asks, or when
    /// somebody else who asks does not wait any longer.
    ///
    /// # Errors
    /// The device was not asked, or it was and has not done it. The error is that
    /// of the service call.
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>>;
}

/// Why a device does not do what somebody wants.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ControlError {
    /// It has no such function.
    #[error("the device cannot do that")]
    NotSupported,
    /// There is no way to it at the moment, for this reason.
    #[error("the device cannot be reached: {0}")]
    Unreachable(String),
    /// It has the function, and not for what it is asked: a mode it does not
    /// know, a number beyond its limits. This says why, in a sentence of its
    /// own.
    #[error("{0}")]
    Unsuitable(String),
    /// It was asked, and it has not done it: its bolt is jammed, it did not come
    /// to its end, or the bridge between refuses. An adapter that is told so while
    /// it asks returns this with the reason, for a person. It does not have to
    /// wait for that.
    #[error("the device has not done it: {0}")]
    NotDone(String),
    /// It has looked at the code itself, and that is not the one, or there is
    /// none.
    #[error("the code does not suit the device: {0}")]
    WrongCode(String),
    /// It has had too many codes that were wrong, and takes none until later.
    #[error("the device takes no code for a while: {0}")]
    NoCodeNow(String),
}

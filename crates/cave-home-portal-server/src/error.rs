// SPDX-License-Identifier: Apache-2.0
//! What can go wrong before the Portal starts. The sentences are for the
//! person at the hub (Charter §6.3).

use cave_home_sign_in::SignInError;
use thiserror::Error;

/// Why the Portal cannot start. No file has been changed then.
#[derive(Debug, Error)]
pub enum PortalError {
    /// There is no sign-in for the people of the home.
    #[error(transparent)]
    SignIn(#[from] SignInError),
}

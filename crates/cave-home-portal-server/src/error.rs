// SPDX-License-Identifier: Apache-2.0
//! What can go wrong before the Portal starts. The sentences are for the
//! person at the hub (Charter §6.3).

use cave_home_sign_in::SignInError;
use std::io;
use std::path::PathBuf;
use thiserror::Error;

/// Why the Portal cannot start. No file has been changed then.
#[derive(Debug, Error)]
pub enum PortalError {
    /// There is no sign-in for the people of the home.
    #[error(transparent)]
    SignIn(#[from] SignInError),
    /// The list of who is signed in is there and cannot be read.
    #[error(
        "the list of who is signed in to your home, `{0}`, cannot be read ({reason}) — make the \
         file readable for cave-home, or delete it: everybody then signs in once more",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
}

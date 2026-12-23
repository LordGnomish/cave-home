// SPDX-License-Identifier: Apache-2.0
//! Why the helpers of a home do not start, or have not kept everything.

use std::io;
use std::path::PathBuf;
use thiserror::Error;

/// Why the helpers do not start, or what is lost when they stop. The
/// sentences are for the person at the hub.
#[derive(Debug, Error)]
pub enum HelpersError {
    /// Nothing changes in a home that has stopped.
    #[error("the home has stopped")]
    Stopped,
    /// They were started outside of a Tokio runtime, and have nowhere to wait.
    #[error("the helpers can only be started in a Tokio runtime")]
    NoRuntime,
    #[error(
        "what your switches, numbers and timers were set to in `{}` cannot be read ({reason}) — \
         make the file readable for cave-home",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
    /// The file was written by a version of the program that knows more.
    #[error(
        "what your switches, numbers and timers were set to in `{}` was saved by a newer version \
         of cave-home — start that version, or put a copy from before it back",
        path.display()
    )]
    Newer { path: PathBuf },
    #[error(
        "what your switches, numbers and timers are set to could not be saved in `{}` ({reason}) \
         — what you changed last is lost",
        path.display()
    )]
    NotSaved { path: PathBuf, reason: io::Error },
}

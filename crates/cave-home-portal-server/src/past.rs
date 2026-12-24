// SPDX-License-Identifier: Apache-2.0
//! What a device has done, for its page.
//!
//! The Portal remembers nothing itself. The program that starts it may know
//! somebody who does ([`Remembers`]); without one the pages show the home as it
//! is now, and have no word about the past.

use cave_home_hub::BoxFuture;
use cave_home_portal::area::Domain;
use cave_home_portal::past::{Recent, Span, Wanted};
use std::fmt;
use std::sync::Arc;

/// Whoever knows what the devices of the home have done.
pub trait Remembers: Send + Sync {
    /// What is asked for, up to the time in it.
    ///
    /// Only somebody who is signed in gets to see it: that is for the Portal to
    /// see to. That few ask at once, and nobody waits for long, is up to whoever
    /// remembers.
    fn recent(&self, asked: Asked) -> BoxFuture<'_, Result<Recent, Forgotten>>;
}

/// What the page of a device wants to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The id of the device.
    pub id: String,
    /// Its kind, which says which of its states count as on
    /// ([`is_on`](cave_home_portal::past::is_on)).
    pub domain: Domain,
    pub wanted: Wanted,
    pub span: Span,
    /// What time it is, in milliseconds since 1970.
    pub now: i64,
}

/// Why there is nothing to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forgotten {
    /// The home remembers nothing, or nothing of this device. The page does not
    /// speak of it.
    Nothing,
    /// Too many ask at the moment. The page says to try again.
    NotNow,
}

/// The one who remembers, if there is one.
#[derive(Clone, Default)]
pub struct Past(pub Option<Arc<dyn Remembers>>);

impl fmt::Debug for Past {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Past").field(&self.0.is_some()).finish()
    }
}
